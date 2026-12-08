use anyhow::{ensure, Context, Result};

/// Add source frames to SMPTE timecode. Drop-frame skips the first two (or
/// four) frame numbers of every minute except each tenth minute.
pub fn shifted(value: &str, offset: i64, fps: f64) -> Result<String> {
    let drop = value.contains(';');
    let parts: Vec<&str> = value.split([':', ';']).collect();
    ensure!(
        parts.len() == 4
            && parts
                .iter()
                .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_digit())),
        "Expected SMPTE timecode HH:MM:SS:FF"
    );
    let n: Vec<i64> = parts
        .iter()
        .map(|p| p.parse())
        .collect::<std::result::Result<_, _>>()?;
    let nominal = fps.round() as i64;
    ensure!(
        nominal > 0 && n[0] < 24 && n[1] < 60 && n[2] < 60 && n[3] < nominal,
        "Timecode exceeds its frame rate"
    );
    let skipped = if drop {
        ensure!(
            (fps - 30000.0 / 1001.0).abs() < 0.001 || (fps - 60000.0 / 1001.0).abs() < 0.001,
            "Drop-frame requires 30000/1001 or 60000/1001 fps"
        );
        nominal / 15
    } else {
        0
    };
    ensure!(
        n[1] % 10 == 0 || n[2] != 0 || n[3] >= skipped,
        "Invalid skipped timecode frame number"
    );
    let minutes = n[0] * 60 + n[1];
    let index = ((minutes * 60 + n[2]) * nominal + n[3]) - skipped * (minutes - minutes / 10);
    let hour_frames = 3600 * nominal - 54 * skipped;
    let frame = index
        .checked_add(offset)
        .context("Timecode offset overflow")?
        .rem_euclid(24 * hour_frames);
    let ten = 600 * nominal - 9 * skipped;
    let within = frame % ten;
    let extra = if within < skipped {
        0
    } else {
        (within - skipped) / (60 * nominal - skipped)
    };
    let display = frame + skipped * (9 * (frame / ten) + extra);
    Ok(format!(
        "{:02}:{:02}:{:02}{}{:02}",
        display / (3600 * nominal),
        (display / (60 * nominal)) % 60,
        (display / nominal) % 60,
        if drop { ';' } else { ':' },
        display % nominal
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn drop_frame_boundaries() {
        let fps = 30000.0 / 1001.0;
        assert_eq!(
            super::shifted("00:00:59;29", 1, fps).unwrap(),
            "00:01:00;02"
        );
        assert_eq!(
            super::shifted("00:09:59;29", 1, fps).unwrap(),
            "00:10:00;00"
        );
        assert_eq!(
            super::shifted("23:59:59;29", 1, fps).unwrap(),
            "00:00:00;00"
        );
    }
}
