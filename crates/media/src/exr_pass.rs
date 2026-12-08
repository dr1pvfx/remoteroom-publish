//! Map OpenEXR part, channel, and view names before decoding selected pixels.
use crate::probe::exr_header;
use anyhow::{ensure, Context, Result};
use exr::{
    block::reader::ChunksReader,
    meta::header::Header,
    prelude::{f16, Compression, IntegerBounds, MetaData, SampleType, Vec2},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufReader, Write},
    path::Path,
};

#[derive(Clone, Debug)]
struct Pass {
    id: String,
    part_index: usize,
    part: String,
    layer: String,
    view: String,
    hero_view: bool,
    kind: &'static str,
    channels: Vec<usize>, // RGBA, XYZ, or one scalar, in component order.
}

fn escape(s: &str) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-_.".contains(&b) {
            out.push(char::from(b));
        } else {
            use std::fmt::Write;
            write!(out, "%{b:02X}").unwrap();
        }
    }
    out
}

fn bounds(b: IntegerBounds) -> Value {
    json!({"x":b.position.x(),"y":b.position.y(),"width":b.size.width(),"height":b.size.height()})
}

impl Pass {
    fn describe(&self, h: &Header) -> Value {
        let names: Vec<_> = self
            .channels
            .iter()
            .map(|&i| h.channels.list[i].name.to_string())
            .collect();
        let types: Vec<_> = self
            .channels
            .iter()
            .map(|&i| format!("{:?}", h.channels.list[i].sample_type))
            .collect();
        let mut label = if self.layer.is_empty() {
            self.part.clone()
        } else {
            self.layer.clone()
        };
        if label.is_empty() {
            label = if self.kind == "color" {
                "RGB"
            } else {
                self.kind
            }
            .to_owned();
        } else if !self.part.is_empty()
            && self.part != label
            && self.part != format!("{label}-{}", self.view)
        {
            label = format!("{} / {label}", self.part);
        }
        if self.kind == "scalar" {
            label = format!("{label} ({})", names[0].rsplit('.').next().unwrap());
        }
        if !self.view.is_empty() {
            label = format!("{label} [{}]", self.view);
        }
        json!({"id":self.id,"label":label,"part":self.part,"layer":self.layer,"view":self.view,
            "channels":names,"channel_types":types,"kind":self.kind,"has_alpha":self.channels.len()==4,
            "data_window":bounds(h.data_window()),"display_window":bounds(h.shared_attributes.display_window)})
    }
    fn score(&self) -> Option<(u8, u8)> {
        if self.kind != "color" {
            return None;
        }
        let name = if self.layer.is_empty() {
            &self.part
        } else {
            &self.layer
        };
        let name = name.to_ascii_lowercase();
        let bare = name
            .strip_suffix(&format!("-{}", self.view.to_ascii_lowercase()))
            .unwrap_or(&name);
        let rank = if matches!(bare, "viewlayer.combined" | "viewlayer.beauty") {
            4
        } else if matches!(
            bare.rsplit('.').next(),
            Some("combined" | "beauty" | "rgba" | "rgb")
        ) {
            3
        } else if bare.is_empty()
            || (self.layer.is_empty() && self.part.eq_ignore_ascii_case(&self.view))
        {
            2
        } else {
            return None;
        };
        let view = if self.view.is_empty() || self.view.eq_ignore_ascii_case("left") {
            2
        } else if self.hero_view {
            1
        } else {
            0
        };
        Some((rank, view))
    }
}

fn inventory(headers: &[Header]) -> Result<Vec<Pass>> {
    let mut passes = Vec::new();
    let mut ids = BTreeSet::new();
    for (part_index, h) in headers.iter().enumerate() {
        ensure!(!h.deep, "Deep EXR requires a flat render");
        let part = h
            .own_attributes
            .layer_name
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default();
        let part_view = h.own_attributes.view_name.as_ref().map(ToString::to_string);
        let views: Vec<_> = h
            .own_attributes
            .multi_view_names
            .iter()
            .flatten()
            .map(ToString::to_string)
            .collect();
        let mut groups = BTreeMap::<(String, String), Vec<(String, usize)>>::new();
        for (i, c) in h.channels.list.iter().enumerate() {
            let name = c.name.to_string();
            let mut pieces: Vec<_> = name.split('.').collect();
            let component = pieces.pop().unwrap();
            let view = if let Some(v) = pieces
                .last()
                .filter(|v| views.iter().any(|name| name == **v))
            {
                let v = v.to_string();
                pieces.pop();
                if let Some(ref pv) = part_view {
                    ensure!(pv == &v, "Conflicting EXR view labels in part '{part}'");
                }
                v
            } else if let Some(ref v) = part_view {
                v.clone()
            } else if pieces.is_empty() {
                views.first().cloned().unwrap_or_default()
            } else {
                String::new()
            };
            groups
                .entry((pieces.join("."), view))
                .or_default()
                .push((component.to_owned(), i));
        }
        for ((layer, view), mut entries) in groups {
            let mut add = |kind, channels: Vec<usize>, extra: &str| -> Result<()> {
                let id = format!(
                    "{}/{}/{}/{}{}",
                    escape(&part),
                    escape(&layer),
                    escape(&view),
                    kind,
                    extra
                );
                ensure!(ids.insert(id.clone()), "Duplicate EXR pass '{id}'");
                passes.push(Pass {
                    id,
                    part_index,
                    part: part.clone(),
                    layer: layer.clone(),
                    view: view.clone(),
                    hero_view: views.first() == Some(&view),
                    kind,
                    channels,
                });
                Ok(())
            };
            for (kind, components) in [("color", ["r", "g", "b"]), ("vector", ["x", "y", "z"])] {
                let component = |s: &str| match s.to_ascii_lowercase().as_str() {
                    "red" => "r".to_owned(),
                    "green" => "g".to_owned(),
                    "blue" => "b".to_owned(),
                    "alpha" => "a".to_owned(),
                    k => k.to_owned(),
                };
                let get = |key| -> Result<Option<usize>> {
                    let mut matches = entries.iter().filter(|(k, _)| component(k) == key);
                    let found = matches.next().map(|(_, i)| *i);
                    ensure!(
                        matches.next().is_none(),
                        "Ambiguous EXR component '{key}' in '{layer}'"
                    );
                    Ok(found)
                };
                let mut mapped = Vec::new();
                for key in components {
                    if let Some(i) = get(key)? {
                        mapped.push(i)
                    }
                }
                if mapped.len() != 3 {
                    continue;
                }
                if kind == "color" {
                    if let Some(i) = get("a")? {
                        mapped.push(i);
                    }
                }
                entries.retain(|(_, idx)| !mapped.contains(idx));
                add(kind, mapped, "")?;
            }
            for (component, i) in entries {
                add("scalar", vec![i], &format!("-{}", escape(&component)))?;
            }
        }
    }
    ensure!(!passes.is_empty(), "EXR contains no channels");
    Ok(passes)
}

fn select<'a>(passes: &'a [Pass], requested: Option<&str>) -> Result<Option<&'a Pass>> {
    if let Some(id) = requested {
        return Ok(Some(passes.iter().find(|p| p.id == id).with_context(
            || format!("EXR pass '{id}' does not exist in this frame"),
        )?));
    }
    let Some(best) = passes.iter().filter_map(Pass::score).max() else {
        return Ok(None);
    };
    let mut top = passes.iter().filter(|p| p.score() == Some(best));
    let winner = top.next();
    Ok(if top.next().is_none() { winner } else { None })
}

fn validate_part(h: &Header) -> Result<()> {
    ensure!(
        h.channels.list.iter().all(|c| c.sampling == Vec2(1, 1)),
        "Subsampled EXR parts require an upsampled flat render"
    );
    ensure!(
        !matches!(h.compression, Compression::HTJ2K32 | Compression::HTJ2K256),
        "HTJ2K EXR compression is unsupported. Save the EXR using ZIP or PIZ compression."
    );
    let size = h.shared_attributes.display_window.size;
    ensure!(
        size.width()
            .checked_mul(size.height())
            .is_some_and(|n| n > 0 && n <= 134217728),
        "EXR display window exceeds the supported pixel count"
    );
    Ok(())
}

pub fn inspect(path: &Path, requested: Option<&str>) -> Result<(Value, Value, Value)> {
    let meta = MetaData::read_from_file(path, false).context("Cannot read OpenEXR headers")?;
    let passes = inventory(&meta.headers)?;
    let choice = select(&passes, requested)?;
    let h = &meta.headers[choice.map_or(0, |p| p.part_index)];
    if choice.is_some() {
        validate_part(h)?
    }
    let mut info = json!({"exr_passes":passes.iter().map(|p|p.describe(&meta.headers[p.part_index])).collect::<Vec<_>>(),
        "exr_pass":null,"exr_selected_pass":null});
    let mut extra = json!({});
    if let Some(p) = choice {
        let selected = p.describe(h);
        info["exr_pass"] = json!(p.id);
        for (out, key) in [
            ("exr_part", "part"),
            ("exr_layer", "layer"),
            ("exr_view", "view"),
            ("exr_channels", "channels"),
            ("has_alpha", "has_alpha"),
        ] {
            info[out] = selected[key].clone();
        }
        info["exr_selected_pass"] = selected;
        extra = exr_header(h)?;
        if p.kind != "color" {
            extra["data_pass"] = json!(true);
        }
    } else {
        info["exr_pass_warning"] = json!(
            "Choose an EXR pass before rendering. This file has no unique default beauty pass."
        );
    }
    let aspect = h.shared_attributes.pixel_aspect;
    let sar = if aspect == 1.0 {
        "1:1".to_string()
    } else {
        format!("{}:100000", (aspect * 100000.).round() as u32)
    };
    let display = h.shared_attributes.display_window.size;
    let stream = json!({"streams":[{"index":0,"codec_type":"video","codec_name":"exr","width":display.width(),
        "height":display.height(),"sample_aspect_ratio":sar,"pix_fmt":if info["has_alpha"]==true {"gbrapf32le"}else{"gbrpf32le"}}]});
    Ok((stream, extra, info))
}

// Timecode advances across a sequence. Only color attributes describe a fixed interpretation.
fn color_signature(header: &Header) -> Result<Value> {
    let extra = exr_header(header)?;
    Ok(json!([
        extra["color_space"],
        extra["chromaticity_space"],
        extra["aces_container_space"],
        format!("{:?}", header.shared_attributes.chromaticities),
        header.own_attributes.frames_per_second,
        header.shared_attributes.pixel_aspect
    ]))
}

pub struct Sequence {
    pass: Value,
    signature: Value,
    alpha: bool,
    flatten_straight: bool,
}
impl Sequence {
    pub fn new(path: &Path, selected: &Value, alpha: bool, straight: bool) -> Result<Self> {
        let meta = MetaData::read_from_file(path, false)?;
        let passes = inventory(&meta.headers)?;
        let p = select(&passes, selected["id"].as_str())?
            .context("Choose an EXR pass before rendering")?;
        Ok(Self {
            pass: selected.clone(),
            signature: color_signature(&meta.headers[p.part_index])?,
            alpha,
            flatten_straight: !alpha && straight && selected["has_alpha"] == true,
        })
    }
    pub fn write_frame(&self, path: &Path, writer: &mut impl Write) -> Result<()> {
        self.decode(path, writer)
            .with_context(|| format!("Cannot decode {}", path.display()))
    }
    fn decode(&self, path: &Path, writer: &mut impl Write) -> Result<()> {
        let reader = exr::block::read(BufReader::new(File::open(path)?), false)?;
        let passes = inventory(reader.headers())?;
        let p = select(&passes, self.pass["id"].as_str())?.context("Missing selected EXR pass")?;
        let h = &reader.headers()[p.part_index];
        validate_part(h)?;
        let desc = p.describe(h);
        for key in ["channels", "channel_types", "display_window"] {
            ensure!(
                desc[key] == self.pass[key],
                "Selected EXR pass changed {key} within the sequence"
            );
        }
        ensure!(
            self.signature == color_signature(h)?,
            "Selected EXR pass changed color, pixel aspect, or FPS within the sequence"
        );
        let display = h.shared_attributes.display_window;
        let data = h.data_window();
        let width = display.size.width();
        let height = display.size.height();
        let pixels = width * height;
        let read_alpha = self.alpha || self.flatten_straight;
        let mut frame = vec![0_u8; pixels * 4 * if read_alpha { 4 } else { 3 }];
        let offset_x = i64::from(data.position.x()) - i64::from(display.position.x());
        let offset_y = i64::from(data.position.y()) - i64::from(display.position.y());
        let mut channel_planes = vec![Vec::<usize>::new(); h.channels.list.len()];
        if p.kind == "scalar" {
            channel_planes[p.channels[0]] = vec![0, 1, 2];
        } else {
            for (idx, &channel) in p.channels.iter().enumerate() {
                if idx != 3 || read_alpha {
                    channel_planes[channel].push([2, 0, 1, 3][idx]);
                }
            }
        }
        if self.alpha && p.channels.len() != 4 {
            let x0 = offset_x.clamp(0, width as i64) as usize;
            let x1 = (offset_x + data.size.width() as i64).clamp(0, width as i64) as usize;
            let y0 = offset_y.clamp(0, height as i64) as usize;
            let y1 = (offset_y + data.size.height() as i64).clamp(0, height as i64) as usize;
            for y in y0..y1 {
                let row = 3 * pixels + y * width;
                for out in frame[(row + x0) * 4..(row + x1) * 4].chunks_exact_mut(4) {
                    out.copy_from_slice(&1f32.to_le_bytes());
                }
            }
        }
        let layer = p.part_index;
        let reader = reader.filter_chunks(true, |_, tile, b| {
            b.layer == layer && tile.is_largest_resolution_level()
        })?;
        let expected_blocks = reader.expected_chunk_count();
        let mut seen = BTreeSet::new();
        reader.decompress_sequential(true, |meta, block| {
            let at = block.index.pixel_position;
            if block.index.layer != layer
                || block.index.level != Vec2(0, 0)
                || !seen.insert((at.x(), at.y()))
            {
                return Err(exr::error::Error::Invalid(
                    "Inconsistent selected EXR part or block position".into(),
                ));
            }
            let h = &meta.headers[layer];
            for line in block.lines(&h.channels) {
                let planes = &channel_planes[line.location.channel];
                if planes.is_empty() {
                    continue;
                }
                let y = offset_y + line.location.position.y() as i64;
                if !(0..height as i64).contains(&y) {
                    continue;
                }
                let x = offset_x + line.location.position.x() as i64;
                let x0 = x.max(0);
                let x1 = (x + line.location.sample_count as i64).min(width as i64);
                if x0 >= x1 {
                    continue;
                }
                let skip = (x0 - x) as usize;
                let n = (x1 - x0) as usize;
                for plane in planes {
                    let first = plane * pixels + y as usize * width + x0 as usize;
                    let dest = &mut frame[first * 4..(first + n) * 4];
                    match h.channels.list[line.location.channel].sample_type {
                        SampleType::F32 if cfg!(target_endian = "little") => {
                            dest.copy_from_slice(&line.value[skip * 4..(skip + n) * 4])
                        }
                        SampleType::F32 => {
                            for (out, v) in dest
                                .chunks_exact_mut(4)
                                .zip(line.read_samples::<f32>().skip(skip))
                            {
                                out.copy_from_slice(&v?.to_le_bytes());
                            }
                        }
                        SampleType::F16 => {
                            for (out, v) in dest
                                .chunks_exact_mut(4)
                                .zip(line.read_samples::<f16>().skip(skip))
                            {
                                out.copy_from_slice(&v?.to_f32().to_le_bytes());
                            }
                        }
                        SampleType::U32 => {
                            for (out, v) in dest
                                .chunks_exact_mut(4)
                                .zip(line.read_samples::<u32>().skip(skip))
                            {
                                out.copy_from_slice(&(v? as f32).to_le_bytes());
                            }
                        }
                    }
                }
            }
            Ok(())
        })?;
        ensure!(
            expected_blocks == seen.len(),
            "The selected EXR pass has incomplete pixels"
        );
        if self.flatten_straight {
            // Composite straight RGB over scene-linear black before the viewing transform.
            let (rgb, alpha) = frame.split_at_mut(3 * pixels * 4);
            for plane in rgb.chunks_exact_mut(pixels * 4) {
                for (value, matte) in plane.chunks_exact_mut(4).zip(alpha.chunks_exact(4)) {
                    let result = f32::from_le_bytes((*value).try_into().unwrap())
                        * f32::from_le_bytes(matte.try_into().unwrap());
                    value.copy_from_slice(&result.to_le_bytes());
                }
            }
            writer.write_all(rgb)?;
        } else {
            writer.write_all(&frame)?;
        }
        Ok(())
    }
}
