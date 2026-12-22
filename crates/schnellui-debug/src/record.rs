use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use clap::Args;

use super::{parse_nonzero_duration, request, Endpoint};

#[derive(Debug, Args)]
pub(super) struct RecordArgs {
    /// New output file. Use .webm for VP9. Existing files are never overwritten.
    path: PathBuf,
    /// Recording length in seconds, or use an ms, s or m suffix.
    #[arg(long, value_parser = parse_nonzero_duration)]
    duration: Duration,
    /// Output frames per second (1–60). Slow captures repeat the last frame.
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..=60))]
    fps: u32,
}

fn encoder_options(path: &Path) -> Result<(&'static str, &'static [&'static str]), String> {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("webm") => Ok((
            "libvpx-vp9",
            &[
                "-deadline",
                "realtime",
                "-cpu-used",
                "5",
                "-row-mt",
                "1",
                "-crf",
                "28",
                "-b:v",
                "0",
            ],
        )),
        Some(ext) if ext.eq_ignore_ascii_case("mp4") => Ok((
            "libx264",
            &[
                "-preset",
                "veryfast",
                "-crf",
                "18",
                "-movflags",
                "+faststart",
            ],
        )),
        _ => Err("record requires a .webm or .mp4 output path".into()),
    }
}

pub(super) fn record(endpoint: &Endpoint, args: RecordArgs) -> Result<(), String> {
    let path = &args.path;
    let (codec, options) = encoder_options(path)?;
    if path.exists() {
        return Err(format!("{} already exists", path.display()));
    }
    // A local absolute path cannot be interpreted as an ffmpeg option or URL.
    let output = std::path::absolute(path).map_err(|error| error.to_string())?;
    let first = request(endpoint, "GET", "/v1/frame", None)?;
    let (width, height) = frame_size(&first)?;
    // Fit resizes inside the initial viewport. 4:2:0 needs even dimensions.
    let filter = format!(
        "scale={width}:{height}:force_original_aspect_ratio=decrease,\
         pad=ceil({width}/2)*2:ceil({height}/2)*2:(ow-iw)/2:(oh-ih)/2,setsar=1"
    );
    let mut encoder = Command::new("ffmpeg")
        .args(["-nostdin", "-loglevel", "error", "-n", "-f", "image2pipe"])
        .args([
            "-framerate",
            &args.fps.to_string(),
            "-c:v",
            "pam",
            "-i",
            "pipe:0",
        ])
        .args(["-vf", &filter, "-pix_fmt", "yuv420p", "-c:v", codec])
        .args(options)
        .arg(output)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|error| {
            format!("cannot start ffmpeg (install ffmpeg with {codec} on PATH): {error}")
        })?;

    // Always close stdin and reap ffmpeg, even if a request or pipe write failed.
    let input = encoder.stdin.take().expect("piped ffmpeg stdin");
    eprintln!("Recording {} at {} fps", path.display(), args.fps);
    let result = stream_frames(endpoint, &args, first, input);
    let status = encoder
        .wait()
        .map_err(|error| format!("waiting for ffmpeg: {error}"))?;
    result?;
    if !status.success() {
        return Err(format!("ffmpeg failed with {status}"));
    }
    println!("{}", path.display());
    Ok(())
}

fn frame_size(frame: &[u8]) -> Result<(u32, u32), String> {
    let invalid = || "invalid PAM frame from debug server".to_string();
    let mut lines = frame
        .strip_prefix(b"P7\n")
        .ok_or_else(invalid)?
        .split(|&byte| byte == b'\n');
    let mut dimension = |prefix: &[u8]| {
        let value = lines.next()?.strip_prefix(prefix)?;
        std::str::from_utf8(value)
            .ok()?
            .parse::<u32>()
            .ok()
            .filter(|&n| n > 0)
    };
    dimension(b"WIDTH ")
        .zip(dimension(b"HEIGHT "))
        .ok_or_else(invalid)
}

fn stream_frames(
    endpoint: &Endpoint,
    args: &RecordArgs,
    mut frame: Vec<u8>,
    mut input: impl Write,
) -> Result<(), String> {
    let fps = u128::from(args.fps);
    let total = (args.duration.as_millis() * fps).div_ceil(1000);
    let started = Instant::now();
    for index in 0..total {
        if index != 0 {
            // Use absolute deadlines so render time does not accumulate. When
            // behind, fill expired slots without issuing a burst of requests.
            let at = Duration::from_secs_f64(index as f64 / f64::from(args.fps));
            std::thread::sleep(at.saturating_sub(started.elapsed()));
            let elapsed = started.elapsed();
            if elapsed < args.duration && elapsed.as_nanos() * fps / 1_000_000_000 <= index {
                frame = request(endpoint, "GET", "/v1/frame", None)?;
            }
        }
        input
            .write_all(&frame)
            .map_err(|error| format!("sending frame to ffmpeg: {error}"))?;
    }
    std::thread::sleep(args.duration.saturating_sub(started.elapsed()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, ScriptInvocation};
    use clap::Parser;

    #[test]
    fn record_accepts_script_syntax_and_bounds_sampling() {
        let parse = |duration, fps| {
            ScriptInvocation::try_parse_from([
                "record",
                "demo.webm",
                "--duration",
                duration,
                "--fps",
                fps,
            ])
        };
        let Command::Record(args) = parse("250ms", "60").unwrap().command else {
            panic!("expected record");
        };
        assert_eq!(args.duration, Duration::from_millis(250));
        assert_eq!(args.fps, 60);
        assert!(parse("0", "30").is_err());
        assert!(parse("1s", "0").is_err());
        assert!(parse("1s", "61").is_err());
    }

    #[test]
    fn file_extension_selects_the_encoder() {
        assert_eq!(
            encoder_options(Path::new("demo.WEBM")).unwrap().0,
            "libvpx-vp9"
        );
        assert_eq!(encoder_options(Path::new("demo.mp4")).unwrap().0, "libx264");
        assert!(encoder_options(Path::new("demo.png")).is_err());
        assert!(encoder_options(Path::new("demo")).is_err());
    }

    #[test]
    fn reads_physical_dimensions_from_the_pam_header() {
        assert_eq!(
            frame_size(b"P7\nWIDTH 301\nHEIGHT 201\n").unwrap(),
            (301, 201)
        );
        assert!(frame_size(b"P7\nWIDTH 0\nHEIGHT 1\n").is_err());
        assert!(frame_size(b"not an image").is_err());
    }
}
