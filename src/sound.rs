//! The same damped taps as Crimson's web controls. No device runs while idle.
use std::sync::atomic::{AtomicBool, Ordering};

const RATE: u32 = 24_000;
static PLAYING: AtomicBool = AtomicBool::new(false);

fn cue(name: &str) -> &'static [(f32, f32, f32)] {
    match name {
        "click" => &[(0.0, 660.0, 0.054)],
        "success" | "preview" => &[(0.0, 480.0, 0.042), (0.066, 935.0, 0.041)],
        "error" => &[(0.0, 295.0, 0.065)],
        _ => &[],
    }
}

fn wave(hits: &[(f32, f32, f32)], volume: f32) -> Vec<u8> {
    let duration = hits.last().map_or(0.0, |h| h.0) + 0.048;
    let samples = (duration * RATE as f32).ceil() as u32;
    let mut out = Vec::with_capacity(44 + samples as usize * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + samples * 2).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    for v in [16, 0x10001, RATE, RATE * 2, 0x00100002] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(samples * 2).to_le_bytes());
    let mut noise = 17_u32;
    for i in 0..samples {
        let mut sample = 0.0;
        for &(delay, pitch, amplitude) in hits {
            let t = i as f32 / RATE as f32 - delay;
            if t < 0.0 {
                continue;
            }
            noise = noise.wrapping_mul(1664525).wrapping_add(1013904223);
            let tap = (std::f32::consts::TAU * pitch * t * (-22.0 * t).exp()).sin();
            let grain = (noise as f32 / u32::MAX as f32 - 0.5) * (-600.0 * t).exp();
            sample += amplitude * (t * 2200.0).min(1.0) * (tap * (-190.0 * t).exp() + grain);
        }
        out.extend_from_slice(&((sample * volume * i16::MAX as f32) as i16).to_le_bytes());
    }
    out
}

#[cfg(windows)]
fn output(data: &[u8]) {
    #[link(name = "winmm")]
    unsafe extern "system" {
        fn PlaySoundW(sound: *const u8, module: *mut std::ffi::c_void, flags: u32) -> i32;
    }
    // SND_MEMORY | SND_NODEFAULT, synchronously on this short-lived worker.
    // SAFETY: the complete PCM file stays alive for the duration of the call.
    unsafe {
        PlaySoundW(data.as_ptr(), std::ptr::null_mut(), 0x0004 | 0x0002);
    }
}

#[cfg(unix)]
fn output(data: &[u8]) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    #[cfg(target_os = "macos")]
    let mut player = {
        let mut p = Command::new("/usr/bin/afplay");
        p.arg("/dev/stdin");
        p
    };
    #[cfg(not(target_os = "macos"))]
    let mut player = Command::new("/usr/bin/aplay");
    let Ok(mut child) = player
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(data);
    }
    let until = Instant::now() + Duration::from_secs(2);
    while matches!(child.try_wait(), Ok(None)) {
        if Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

pub fn play(event: &str, volume: f32) {
    let hits = cue(event);
    if hits.is_empty()
        || !volume.is_finite()
        || volume <= 0.0
        || PLAYING.swap(true, Ordering::AcqRel)
    {
        return;
    }
    let result = std::thread::Builder::new()
        .name("interface sound".into())
        .spawn(move || {
            output(&wave(hits, volume.min(1.0)));
            PLAYING.store(false, Ordering::Release);
        });
    if result.is_err() {
        PLAYING.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_mono_cues_respect_volume_and_decay_to_silence() {
        for id in ["click", "success", "preview", "error"] {
            let buf = wave(cue(id), 1.0);
            assert_eq!(&buf[8..16], b"WAVEfmt ");
            assert_eq!(&buf[20..24], &[1, 0, 1, 0]);
            assert_eq!(
                u32::from_le_bytes(buf[40..44].try_into().unwrap()) as usize,
                buf.len() - 44
            );
            assert!(buf.len() < 6000);
            assert!(buf[44..].iter().any(|&n| n != 0));
            assert!(buf[buf.len() - 20..].iter().all(|&n| n == 0));
            assert!(wave(cue(id), 0.0)[44..].iter().all(|&n| n == 0));
        }
        assert!(cue("unknown").is_empty());
    }
}
