//! A clip goes into an `.opus` file and the same number of samples comes back.
//!
//! Opus codes whole frames and runs behind its input, so a round trip is longer
//! than the audio at both ends unless two corrections are made. RFC 7845 §4.2
//! covers the front (the pre-skip) and §4.4 the back (the end-trim), and this
//! exercises the pair of them together, because each one is invisible on its
//! own: a stream that keeps its padding still sounds right played once, and a
//! stream that loses its tail still has a plausible length.

mod common;
use common::*;
use opus_pure::{
    Application, Error, MAX_PACKET_BYTES, MAX_PACKET_SAMPLES, OggOpusReader, OpusEncoder, OpusHead,
    OpusTags, Trim, packet,
};

/// Rate, channels, bitrate.
const CASES: &[(i32, usize, i32)] = &[
    (48_000, 1, 96_000),
    (48_000, 2, 128_000),
    (24_000, 2, 48_000),
    (16_000, 1, 24_000),
    (12_000, 1, 20_000),
    (8_000, 1, 16_000),
];

fn encode_gapless(rate: i32, channels: usize, bitrate: i32, pcm: &[f32]) -> Vec<u8> {
    let mut encoder = OpusEncoder::new(rate, channels, Application::Audio).unwrap();
    encoder.bitrate_bps = bitrate;
    encoder.encode_ogg(pcm, Vec::new()).unwrap()
}

/// Decode a stream to interleaved PCM with both trims applied. Mirrors
/// `examples/decode.rs`.
fn decode_trimmed(bytes: &[u8], rate: i32) -> Vec<f32> {
    let mut reader = OggOpusReader::new_strict(std::io::Cursor::new(bytes)).unwrap();
    let head = reader.head().clone();
    let channels = head.channel_count as usize;
    let mut decoder = head.decoder(rate).unwrap();
    let mut trim = Trim::new(&head, rate, channels).unwrap();

    let mut block = vec![0.0f32; MAX_PACKET_SAMPLES * channels];
    let mut pcm = Vec::new();
    for p in reader.packets() {
        let p = p.unwrap();
        let n = decoder
            .decode(&p.data, MAX_PACKET_SAMPLES, &mut block)
            .unwrap();
        pcm.extend_from_slice(trim.keep(&p, &block[..n * channels]));
    }
    assert_eq!(
        trim.samples_emitted() as usize * channels,
        pcm.len(),
        "Trim's own count disagrees with what it handed back"
    );
    pcm
}

/// Interleaved test audio, `total` sample frames per channel.
fn source(rate: i32, channels: usize, total: usize) -> Vec<f32> {
    let mono = music_like(rate, total);
    if channels == 2 {
        interleave(&[mono.clone(), speech_like(rate, total)])
    } else {
        mono
    }
}

/// Lengths worth trying: on a frame boundary, and either side of one, since the
/// end-trim is exactly what handles the clip that does not divide evenly.
fn lengths(rate: i32) -> Vec<usize> {
    let frame = (rate / 50) as usize;
    let base = rate as usize / 2; // half a second, a whole number of frames
    vec![base, base + 1, base - 1, base + frame / 2, base + frame - 1]
}

/// The point of the whole exercise: what comes out is the length of what went
/// in, to the sample, whatever the clip's length happens to be.
#[test]
fn a_round_trip_returns_exactly_the_samples_that_went_in() {
    for &(rate, channels, bitrate) in CASES {
        for total in lengths(rate) {
            let src = source(rate, channels, total);
            let file = encode_gapless(rate, channels, bitrate, &src);
            let out = decode_trimmed(&file, rate);
            assert_eq!(
                out.len() / channels,
                total,
                "{rate} Hz/{channels}ch, {total} samples: round trip changed the length by {}",
                out.len() as i64 / channels as i64 - total as i64,
            );
        }
    }
}

/// The trimmed output starts where the source does. A pre-skip applied even one
/// sample wrong shows up here as a non-zero lag, which every other fidelity
/// test in this crate removes by construction.
#[test]
fn the_trimmed_output_needs_no_realignment() {
    for &(rate, channels, bitrate) in CASES {
        let total = rate as usize / 2 + 7;
        let src = source(rate, channels, total);
        let file = encode_gapless(rate, channels, bitrate, &src);
        let out = decode_trimmed(&file, rate);

        // Measure one channel: interleaved correlation would mix the two.
        let (a, b) = (
            deinterleave(&out, channels, 0),
            deinterleave(&src, channels, 0),
        );
        let (corr, lag) = aligned_correlation(&a, &b, 480);
        assert_eq!(
            lag, 0,
            "{rate} Hz/{channels}ch: output is {lag} samples late"
        );
        assert!(corr > 0.9, "{rate} Hz/{channels}ch: correlation {corr}");
    }
}

/// The end of the audio is audio, not the silence that padded the last frame.
///
/// This is the failure the pre-skip padding prevents: stop feeding the encoder
/// at the end of the input and its last `pre_skip` samples stay inside it, so a
/// file of exactly the right length ends in a fade to nothing.
#[test]
fn the_tail_of_the_audio_survives_the_encoder_delay() {
    for &(rate, channels, bitrate) in CASES {
        let total = rate as usize / 2 + 7;
        let src = source(rate, channels, total);
        let file = encode_gapless(rate, channels, bitrate, &src);
        let out = decode_trimmed(&file, rate);

        // The last 10 ms — well inside the 6.5 ms of encoder delay that would
        // otherwise be missing, plus the frame padding around it.
        let tail = rate as usize / 100 * channels;
        let (a, b) = (&out[out.len() - tail..], &src[src.len() - tail..]);
        let corr = correlation(a, b);
        assert!(
            corr > 0.7,
            "{rate} Hz/{channels}ch: last 10 ms correlates {corr} with the source"
        );
        assert!(
            energy(a) > energy(b) * 0.25,
            "{rate} Hz/{channels}ch: the audio fades out at the end"
        );
    }
}

/// The final granule is the pre-skip plus the audio, and the packets carry at
/// least that much. Under-claiming is the end-trim; over-claiming would promise
/// audio the file does not contain.
#[test]
fn the_final_granule_claims_the_audio_and_no_more() {
    for &(rate, channels, bitrate) in CASES {
        for total in lengths(rate) {
            let src = source(rate, channels, total);
            let file = encode_gapless(rate, channels, bitrate, &src);

            let mut r = OggOpusReader::new_strict(std::io::Cursor::new(&file)).unwrap();
            let pre_skip = i64::from(r.head().pre_skip);
            let (mut decodable, mut final_granule) = (0i64, -1i64);
            while let Some(p) = r.read_packet().unwrap() {
                decodable += packet::samples_48k(&p.data).unwrap() as i64;
                if p.page_granule >= 0 {
                    final_granule = p.page_granule;
                }
            }

            let label = format!("{rate} Hz/{channels}ch, {total} samples");
            let expected = pre_skip + (total * (48_000 / rate as usize)) as i64;
            assert_eq!(final_granule, expected, "{label}: final granule");
            assert!(
                decodable >= final_granule,
                "{label}: granule promises {} samples the packets do not carry",
                final_granule - decodable
            );
            // A full packet of padding would mean we flushed once too often.
            assert!(decodable - final_granule < 960, "{label}: excess padding");
        }
    }
}

/// A decoder that ignores the end-trim gets padding it should not have. This
/// pins the size of what the documented recipe used to hand back, so the
/// difference stays a fact rather than a claim.
#[test]
fn ignoring_the_end_trim_leaves_padding_behind() {
    let (rate, channels) = (48_000i32, 1usize);
    let frame = (rate / 50) as usize;
    let total = rate as usize / 2 + frame / 3;
    let src = source(rate, channels, total);
    let file = encode_gapless(rate, channels, 96_000, &src);

    // Pre-skip only, the way the recipe read before `Trim` existed.
    let mut r = OggOpusReader::new_strict(std::io::Cursor::new(&file)).unwrap();
    let head = r.head().clone();
    let mut d = head.decoder(rate).unwrap();
    let mut block = vec![0.0f32; MAX_PACKET_SAMPLES * channels];
    let mut pcm = Vec::new();
    for p in r.packets() {
        let n = d
            .decode(&p.unwrap().data, MAX_PACKET_SAMPLES, &mut block)
            .unwrap();
        pcm.extend_from_slice(&block[..n * channels]);
    }
    pcm.drain(..head.pre_skip as usize * channels);

    let extra = pcm.len() / channels - total;
    assert!(
        extra > 0 && extra < frame,
        "expected under one frame of padding, got {extra} samples"
    );
    assert_eq!(decode_trimmed(&file, rate).len() / channels, total);
}

/// When the input plus delay fills a packet exactly, one more sample needs
/// a second packet and one fewer needs a one-sample end trim.
#[test]
fn short_clips_straddle_the_delay_boundary_at_every_rate() {
    for rate in [8_000, 12_000, 16_000, 24_000, 48_000] {
        for channels in [1, 2] {
            for application in [
                Application::Audio,
                Application::Voip,
                Application::RestrictedLowDelay,
            ] {
                let mut encoder = OpusEncoder::new(rate, channels, application).unwrap();
                let head = OpusHead::for_encoder(&encoder, rate as u32);
                let frame = rate as usize / 50;
                let edge = frame - encoder.lookahead();
                for len in [0, 1, edge - 1, edge, edge + 1, frame - 1, frame, frame + 1] {
                    let pcm = vec![0.0; len * channels];
                    let file = encoder.encode_ogg(&pcm, Vec::new()).unwrap();
                    let mut reader = OggOpusReader::new_strict(&file[..]).unwrap();
                    assert_eq!(reader.head(), &head);
                    let packets = reader
                        .packets()
                        .collect::<opus_pure::Result<Vec<_>>>()
                        .unwrap();
                    let last = packets.last().unwrap();
                    assert!(last.end_of_stream);
                    let expected = u64::from(head.pre_skip) + len as u64 * 48_000 / rate as u64;
                    assert_eq!(last.page_granule as u64, expected);
                    assert_eq!(packets.len() as u64, expected.div_ceil(960));
                    assert_eq!(
                        decode_trimmed(&file, rate).len(),
                        pcm.len(),
                        "{rate} Hz, {channels} ch, {application:?}, {len} samples"
                    );
                }
            }
        }
    }
}

#[test]
fn a_new_clip_keeps_settings_and_discards_the_previous_stream() {
    let mut encoder = OpusEncoder::new(48_000, 2, Application::Audio).unwrap();
    encoder.bitrate_bps = 192_000;
    encoder.complexity = 6;
    let mut pcm = vec![0.0; 1919 * 2];
    pcm[1918 * 2] = 0.75;
    pcm[1918 * 2 + 1] = -0.5;
    let mut tags = OpusTags::new();
    tags.push("TITLE", "Impulse").unwrap();
    let file = encoder
        .encode_ogg_with_tags(&pcm, Vec::new(), tags.clone())
        .unwrap();
    let reader = OggOpusReader::new_strict(&file[..]).unwrap();
    assert_eq!(reader.tags(), &tags);
    encoder
        .encode(&[0.2; 1920], 960, &mut [0; MAX_PACKET_BYTES])
        .unwrap();
    assert_eq!(
        encoder
            .encode_ogg_with_tags(&pcm, Vec::new(), tags)
            .unwrap(),
        file
    );
    assert_eq!(encoder.bitrate_bps, 192_000);
    assert_eq!(encoder.complexity, 6);
}

/// Compare both containers against the raw integer encoder including the
/// second packet that carries the delayed end of the first.
#[test]
fn integer_clips_preserve_the_raw_packet_bytes() {
    use opus_pure::CafOpusReader;
    use std::io::Cursor;

    let mut encoder = OpusEncoder::new(16_000, 2, Application::Voip).unwrap();
    let mut pcm = vec![0i16; 320 * 2];
    pcm[0] = i16::MIN;
    pcm[311 * 2 + 1] = i16::MAX;
    let mut packet = vec![0; MAX_PACKET_BYTES];
    let n = encoder.encode_s16(&pcm, 320, &mut packet).unwrap();
    let first = packet[..n].to_vec();
    let n = encoder.encode_s16(&[0; 640], 320, &mut packet).unwrap();
    let expected = vec![first, packet[..n].to_vec()];

    let ogg = encoder.encode_ogg_s16(&pcm, Vec::new()).unwrap();
    let mut reader = OggOpusReader::new_strict(&ogg[..]).unwrap();
    assert_eq!(
        reader
            .packets()
            .map(|p| p.unwrap().data)
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(decode_trimmed(&ogg, 16_000).len(), pcm.len());
    let caf = encoder
        .encode_caf_s16(&pcm, Cursor::new(Vec::new()))
        .unwrap()
        .into_inner();
    let mut reader = CafOpusReader::new(Cursor::new(caf)).unwrap();
    assert_eq!(reader.audio_samples_48k(), 960);
    assert_eq!(
        reader
            .packets()
            .map(|p| p.unwrap().data)
            .collect::<Vec<_>>(),
        expected
    );
}

#[test]
fn invalid_pcm_or_settings_write_no_headers() {
    let mut encoder = OpusEncoder::new(48_000, 2, Application::Audio).unwrap();
    let mut bytes = Vec::new();
    assert!(matches!(
        encoder.encode_ogg(&[0.; 3], &mut bytes),
        Err(Error::InvalidArgument(_))
    ));
    assert!(matches!(
        encoder.encode_caf_s16(&[0; 3], std::io::Cursor::new(&mut bytes)),
        Err(Error::InvalidArgument(_))
    ));
    encoder.bitrate_bps = 0;
    assert!(matches!(
        encoder.encode_ogg(&[0.; 2], &mut bytes),
        Err(Error::InvalidArgument(_))
    ));
    assert!(bytes.is_empty());
}

#[test]
fn a_failed_final_flush_is_an_encode_error() {
    use std::io::{self, Write};

    struct FailFlush;
    impl Write for FailFlush {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }
    let mut encoder = OpusEncoder::new(48_000, 1, Application::Audio).unwrap();
    assert!(matches!(encoder.encode_ogg(&[0.0; 1], FailFlush),
        Err(Error::Io(e)) if e.kind() == io::ErrorKind::BrokenPipe));
}
