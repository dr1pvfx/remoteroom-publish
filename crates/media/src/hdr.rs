use crate::setting;
use anyhow::{bail, ensure, Context, Result};
use regex::Regex;
use serde_json::Value;
use std::{
    fs::OpenOptions,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

#[derive(Default)]
pub struct Hdr {
    pub encoder: Vec<String>,
    boxes: Vec<([u8; 4], Vec<u8>)>,
}

impl Hdr {
    pub fn parse(hdr: &Value) -> Result<Self> {
        let mut result = Self::default();
        if let Some(master) = setting(hdr, "master_display") {
            let re = Regex::new(
                r"^G\((\d+),(\d+)\)B\((\d+),(\d+)\)R\((\d+),(\d+)\)WP\((\d+),(\d+)\)L\((\d+),(\d+)\)$",
            )?;
            let c = re
                .captures(master)
                .context("Invalid master_display. Expected G(x,y)B(x,y)R(x,y)WP(x,y)L(max,min)")?;
            let nums: Vec<u32> = (1..=10)
                .map(|i| c[i].parse())
                .collect::<std::result::Result<_, _>>()?;
            ensure!(
                nums[..8].iter().all(|n| *n <= 50000) && nums[8] > nums[9],
                "Invalid mastering display coordinates or luminance"
            );
            let mut payload = Vec::new();
            for n in &nums[..8] {
                payload.extend((*n as u16).to_be_bytes());
            }
            for n in &nums[8..] {
                payload.extend(n.to_be_bytes());
            }
            result.boxes.push((*b"mdcv", payload));
            result.encoder.push(format!("master-display={master}"));
        }
        let cll = &hdr["max_cll"];
        let fall = &hdr["max_fall"];
        if !cll.is_null() || !fall.is_null() {
            let max = u16::try_from(
                cll.as_u64()
                    .context("max_cll requires max_fall and a nonnegative integer")?,
            )?;
            let avg = u16::try_from(
                fall.as_u64()
                    .context("max_fall requires max_cll and a nonnegative integer")?,
            )?;
            ensure!(max >= avg, "max_fall exceeds max_cll");
            result
                .boxes
                .push((*b"clli", [max.to_be_bytes(), avg.to_be_bytes()].concat()));
            result.encoder.push(format!("max-cll={max},{avg}"));
        }
        Ok(result)
    }

    /// The MOV muxer cannot set mastering data on a ProRes stream from codec
    /// flags. Extend the video sample entry in the trailing moov box. All
    /// media chunks precede this box, so their absolute offsets stay valid.
    pub fn write_container(&self, path: &Path) -> Result<()> {
        if self.boxes.is_empty() {
            return Ok(());
        }
        let mut f = OpenOptions::new().read(true).write(true).open(path)?;
        let total = f.metadata()?.len();
        let mut at = 0;
        while at + 8 <= total {
            f.seek(SeekFrom::Start(at))?;
            let mut head = [0; 8];
            f.read_exact(&mut head)?;
            let mut size = u32::from_be_bytes(head[..4].try_into()?) as u64;
            let header = if size == 1 {
                let mut b = [0; 8];
                f.read_exact(&mut b)?;
                size = u64::from_be_bytes(b);
                16
            } else {
                8
            };
            if size == 0 {
                size = total - at
            }
            ensure!(
                size >= header && size <= total - at,
                "Invalid output container"
            );
            if &head[4..] == b"moov" {
                ensure!(
                    at + size == total && header == 8 && size <= 256 * 1024 * 1024,
                    "Expected trailing bounded movie header"
                );
                f.seek(SeekFrom::Start(at))?;
                let mut data = vec![0; size as usize];
                f.read_exact(&mut data)?;
                let chain =
                    sample_entry(&data).context("No video sample entry for HDR metadata")?;
                let entry = *chain.last().unwrap();
                let end = entry + atom_size(&data, entry)?;
                let mut insert = Vec::new();
                for (typ, payload) in &self.boxes {
                    let existing = children(&data, entry + 86, end)?
                        .into_iter()
                        .find(|i| data[i + 4..i + 8] == *typ);
                    if let Some(i) = existing {
                        ensure!(
                            atom_size(&data, i)? == 8 + payload.len(),
                            "Invalid HDR sample entry"
                        );
                        data[i + 8..i + 8 + payload.len()].copy_from_slice(payload);
                    } else {
                        insert.extend(((payload.len() + 8) as u32).to_be_bytes());
                        insert.extend(typ);
                        insert.extend(payload);
                    }
                }
                for i in chain {
                    let new = u32::try_from(atom_size(&data, i)? + insert.len())?;
                    data[i..i + 4].copy_from_slice(&new.to_be_bytes());
                }
                data.splice(end..end, insert);
                f.seek(SeekFrom::Start(at))?;
                f.write_all(&data)?;
                return Ok(());
            }
            at += size;
        }
        bail!("Missing movie header")
    }
}
fn atom_size(data: &[u8], i: usize) -> Result<usize> {
    Ok(u32::from_be_bytes(
        data.get(i..i + 4)
            .context("Incomplete movie header")?
            .try_into()?,
    ) as usize)
}
fn children(data: &[u8], mut at: usize, end: usize) -> Result<Vec<usize>> {
    let mut list = Vec::new();
    while at < end {
        let n = atom_size(data, at)?;
        ensure!(
            n >= 8 && n <= end - at && end <= data.len(),
            "Invalid movie atom size"
        );
        list.push(at);
        at += n;
    }
    Ok(list)
}
fn sample_entry(data: &[u8]) -> Result<Vec<usize>> {
    let mut chains = vec![vec![0_usize]];
    for tag in [b"trak", b"mdia", b"minf", b"stbl", b"stsd", b"vide"] {
        let mut next = Vec::new();
        for path in chains {
            let parent = *path.last().unwrap();
            let header = if tag == b"vide" { 16 } else { 8 };
            for pos in children(data, parent + header, parent + atom_size(data, parent)?)? {
                let typ = &data[pos + 4..pos + 8];
                let ok = if tag == b"vide" {
                    matches!(
                        typ,
                        b"avc1" | b"hvc1" | b"hev1" | b"ap4h" | b"apch" | b"apcn" | b"apcs"
                    )
                } else {
                    typ == tag
                };
                if ok {
                    let mut p = path.clone();
                    p.push(pos);
                    next.push(p);
                }
            }
        }
        chains = next;
    }
    chains
        .into_iter()
        .next()
        .context("No supported video track")
}
