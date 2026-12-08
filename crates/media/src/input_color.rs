use crate::setting;
use serde_json::Value;

// Common EXR labels also identify color evidence when the selected studio
// config has no matching transform. The artist can then correct the override.
const EXR_NAMES: &[(&str, &[&str])] = &[
    (
        "ACEScg",
        &["ACEScg", "ACES - ACEScg", "lin_ap1", "lin_ap1_scene", "AP1"],
    ),
    (
        "ACES2065-1",
        &[
            "ACES2065-1",
            "ACES - ACES2065-1",
            "lin_ap0",
            "lin_ap0_scene",
            "AP0",
        ],
    ),
    (
        "Linear Rec.709 (sRGB)",
        &[
            "Linear Rec.709 (sRGB)",
            "lin_rec709_scene",
            "lin_rec709",
            "Linear Rec.709",
        ],
    ),
    ("ACEScct", &["ACEScct", "ACES - ACEScct"]),
    ("ACEScc", &["ACEScc", "ACES - ACEScc"]),
];

fn compact(label: &str) -> String {
    label
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn names(catalog: &Value) -> impl Iterator<Item = (&str, &str)> {
    catalog["aliases"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, space)| Some((name.as_str(), space.as_str()?)))
}

pub fn resolve<'a>(catalog: &'a Value, label: &str) -> Option<&'a str> {
    let literal = label.trim();
    let configured = |name: &str| {
        names(catalog)
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
    };
    if let Some(found) = configured(literal) {
        return Some(found);
    }
    if let Some(role) = catalog["roles"]
        .as_object()?
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(literal))
    {
        return role.1.as_str();
    }
    let key = compact(literal);
    if key.is_empty() {
        return None;
    }
    if let Some((_, space)) = names(catalog).find(|(name, _)| compact(name) == key) {
        return Some(space);
    }
    let (_, variants) = EXR_NAMES
        .iter()
        .find(|(_, all)| all.iter().any(|name| compact(name) == key))?;
    variants.iter().find_map(|name| configured(name))
}

pub fn filename_space<'a>(catalog: &'a Value, stem: &str, exr: bool) -> Option<&'a str> {
    // Compare complete tokens, allowing OCIO spaces and aliases to use spaces,
    // dots, underscores or hyphens interchangeably. Prefer the longest match,
    // then the rightmost match for equal-length candidates.
    let tokens: Vec<_> = stem
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect();
    let mut candidates = std::collections::HashMap::new();
    if exr {
        for (space, labels) in EXR_NAMES {
            for label in *labels {
                candidates.insert(compact(label), *space);
            }
        }
    }
    for (alias, space) in names(catalog) {
        candidates.insert(compact(alias), space);
    }
    let max = candidates.keys().map(String::len).max().unwrap_or(0);
    let mut best = None;
    let mut longest = 0;
    for start in 0..tokens.len() {
        let mut window = String::new();
        for token in &tokens[start..] {
            window.push_str(token);
            if window.len() > max {
                break;
            }
            if window.len() >= longest {
                if let Some(&space) = candidates.get(&window) {
                    best = Some(space);
                    longest = window.len();
                }
            }
        }
    }
    best
}

pub fn tag<'a>(tags: &'a Value, keys: &[&str]) -> Option<&'a str> {
    let obj = tags.as_object()?;
    keys.iter().find_map(|name| {
        obj.iter().find_map(|(k, v)| {
            if k.eq_ignore_ascii_case(name) {
                v.as_str().map(str::trim).filter(|s| !s.is_empty())
            } else {
                None
            }
        })
    })
}

pub fn detected<'a>(
    catalog: &'a Value,
    exr: bool,
    stem: &str,
    header: &'a Value,
    video: &'a Value,
    format_tags: &'a Value,
) -> (&'a str, &'static str) {
    let stream = &video["tags"];
    let extension_rule = setting(catalog, "file_rule");
    let specific = extension_rule.filter(|_| catalog["specific_file_rule"] == true);
    let embedded = setting(header, "color_space")
        .or_else(|| {
            tag(
                stream,
                &["ocio:colorspace", "oiio:colorspace", "colorspace"],
            )
        })
        .or_else(|| {
            tag(
                format_tags,
                &["ocio:colorspace", "oiio:colorspace", "colorspace"],
            )
        });
    let movie_output = (!exr)
        .then(|| {
            tag(format_tags, &["output_colorspace"]).or_else(|| tag(stream, &["output_colorspace"]))
        })
        .flatten();
    let filename = filename_space(catalog, stem, exr);
    let video_transfer = if exr {
        None
    } else {
        match setting(video, "color_transfer") {
            Some("smpte2084") => Some("Rec.2100-PQ - Display"),
            Some("arib-std-b67") => Some("Rec.2100-HLG - Display"),
            Some("bt709") => Some("Rec.1886 Rec.709 - Display"),
            Some("iec61966-2-1") => Some("sRGB - Display"),
            _ => None,
        }
    };
    // The movie's output tag describes its current pixels. Its source-color
    // tags describe the previous render and must never be applied a second time.
    let candidates = [
        (
            (header["data_pass"] == true).then_some("data"),
            "EXR data pass",
        ),
        (movie_output, "published output color space"),
        (specific, "OCIO file rule"),
        (embedded, "embedded color space"),
        (video_transfer, "video transfer metadata"),
        (filename, "filename"),
        (
            setting(header, "aces_container_space"),
            "ACES image container",
        ),
        (setting(header, "chromaticity_space"), "EXR chromaticities"),
    ];
    let (label, reason) = candidates
        .into_iter()
        .find_map(|(space, reason)| space.map(|s| (s, reason)))
        .unwrap_or({
            if exr {
                ("ACEScg", "EXR default (ACEScg)")
            } else if let Some(s) = extension_rule {
                (s, "OCIO file rule")
            } else {
                ("Rec.1886 Rec.709 - Display", "assumed")
            }
        });
    (resolve(catalog, label).unwrap_or(label), reason)
}
