//! Encode a WAV file to a playable `.opus` file.
//!
//!   cargo run --release --example encode -- input.wav output.opus [bitrate]
//!
//! `encode_ogg_with_tags` flushes the encoder delay and records the exact
//! end of the clip. Decoding with `Trim` in `examples/decode.rs` returns
//! the original number of samples even for a partial final frame.

#[path = "common/wav.rs"]
mod wav;

use opus_pure::{Application, OpusEncoder, OpusTags};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: {} <input.wav> <output.opus> [bitrate_bps]", args[0]);
        std::process::exit(2);
    }
    let bitrate: i32 = args
        .get(3)
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(64_000);

    let input = wav::read(&args[1])?;
    if input.samples.is_empty() {
        return Err(format!("{}: no audio samples", args[1]).into());
    }
    let channels = input.channels as usize;
    let rate = input.sample_rate as i32;

    let mut encoder = OpusEncoder::new(rate, channels, Application::Audio)?;
    encoder.bitrate_bps = bitrate;

    let mut tags = OpusTags::new();
    tags.push("ENCODER", concat!("opus-pure ", env!("CARGO_PKG_VERSION")))?;
    let file = std::fs::File::create(&args[2])?;
    let sink = encoder.encode_ogg_with_tags(&input.samples, std::io::BufWriter::new(file), tags)?;

    let bytes = sink.get_ref().metadata()?.len();
    let samples = input.samples.len() / channels;
    let secs = samples as f64 / rate as f64;
    println!(
        "{} -> {}\n  {channels} ch @ {rate} Hz, {samples} samples/ch ({secs:.2} s of audio)\n  \
         {bytes} bytes including headers = {:.1} kb/s (audio target {:.1} kb/s)",
        args[1],
        args[2],
        bytes as f64 * 8.0 / secs / 1000.0,
        bitrate as f64 / 1000.0,
    );
    Ok(())
}
