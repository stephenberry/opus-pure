# Changelog

Notable changes to this crate, newest first. Nothing is recorded here from before the first public release; what this crate changed relative to the fork it came from is described in [ATTRIBUTION.md](ATTRIBUTION.md).

## 0.2.7 — 2026-12-23

- `OpusEncoder::encode_ogg` and `encode_caf` write gapless clips. Both have `_s16` variants for 16-bit PCM.
- `OggOpusReader::new_strict` detects missing pages and premature EOF in finished files. The default reader still accepts live streams.

## 0.2.6 — 2026-11-29

- **Fixed CELT sounds starting too quiet after digital silence.** The encoder did not reset its band energies after a silent frame as the decoder does, so the first frames of a sound after silence could decode up to 20 dB too quiet. Thanks to @Sugo-Labs (#10).
- **Fixed lost bits at the end of some CELT frames.** A frame that left bits unused could lose up to 32 of its last-coded pulse and energy bits, which the decoder read as zeros. The error was usually small, and largest at high bitrates and narrow bandwidths.
- **SILK decoding now matches libopus where it used to drift.** A filter-stability limit was slightly too loose, so some frames skipped a correction libopus applies, and the decode drifted from libopus from that frame on. Thanks to @Concombre37 (#13).
- **CELT VBR analysis now uses the real bitrate.** Under VBR the encoder judged every frame as if it were coding at 510 kb/s, which skewed its time-frequency, intensity-stereo and band-boost decisions. They now follow the target bitrate as in libopus. Constrained VBR also caps each frame before analysis, as libopus does, so 2.5 ms frames land on their target instead of up to twice as high, and the spreading, pitch-prefilter and energy decisions size themselves from that cap. Hybrid frames spread as libopus's do. The allocation trim deliberately stays at its normal value below 64 kb/s rather than following libopus's lower one, which measured 0.7 to 1.2 dB worse in SNR here and no better in PEAQ; CBR and long packets, which used the lower value before, gain that much. Thanks to @Sugo-Labs (#11).
- **Silent VBR frames are 2 bytes**, as in libopus, rather than 4, and a stretch of silence no longer pushes the rate up after it ends.
- **Stereo input codes its mono downmix when the bitrate cannot pay for the image**, as libopus does: below about 17 kb/s for music and 19 kb/s for speech at 20 ms, higher for shorter frames. SILK fades the side channel out over one packet first. At 2.5 ms and 24 kb/s stereo now matches libopus's 9 dB SNR at the target rate; at 16 kb/s stereo speech the downmix scores slightly better in PEAQ than the image did. `OpusEncoder::force_channels` keeps or drops the image at any rate. Two departures from libopus: a 40 ms or longer packet's switch to mono no longer sticks after the rate rises again, and CELT's first mono frame predicts its energies from the same base the decoder uses.
- **2.5 and 5 ms frames can drop to narrowband at low bitrates**, as in libopus. They were held at wideband by a limit only SILK needs.
- Fixed a CELT frame at complexity 0 with no room left to signal its spreading being coded with a different spreading than the decoder applies.

## 0.2.5 — 2026-11-23

- **Core Audio Format (`.caf`) mux and demux.** Apple's audio frameworks record and play Opus only inside CAF, and little else reads one; `CafOpusReader` and `CafOpusWriter` present the Ogg pair's API over that container, so a recording moves between the two packet for packet, without decoding. The packet table's priming and remainder frames carry across as pre-skip and end-trim, so the gapless recipe works unchanged. Files written here decode through Apple's tools to the sample; a recording from Apple's encoder is in `tests/fixtures/` and read in CI. Mono and stereo. `CafOpusReader::read_packet_into` and `rewind` loop a file without allocating, as the Ogg reader's do.
- `Error::InvalidStream` now covers both containers, and its message no longer names Ogg.

## 0.2.4 — 2026-11-23

- **Fixed corrupt CELT packets on low-pitched audio.** A pitch period near 1024 samples (about 47 Hz at 48 kHz) was signalled out of range, and every decoder, libopus included, decoded the rest of that packet as garbage, often as loud bursts. Thanks to @lunateque (#8) and @Sugo-Labs (#9).

## 0.2.3 — 2026-11-07

- **Builds for 32-bit x86** (`i686-linux-android` and others). The x86 kernels imported `std::arch::x86_64`, which that target lacks.

## 0.2.2 — 2026-09-28

- **Reading and decoding a stream no longer allocate once warm**, including at a loop point. The range decoder borrows the packet instead of copying it, tonality analysis keeps its downmix scratch in the encoder state, the multistream decoder rebuilds each stream's packet into one reused buffer, a packet's frame table is held inline, and the Ogg reader reassembles packets in one reused buffer. `tests/ogg_playback_alloc.rs` holds a looping playback to zero allocations after its first pass.
- **`OggOpusReader::read_packet_into`** fills an `OggPacket` the caller keeps, where `read_packet` returns a new one. `OggPacket::default()` is the empty one to start from.
- **`OggOpusReader::rewind`** goes back to the first audio packet of a source that can seek, without reading the header pages again. It replaces rebuilding the reader to loop.
- **`OpusDecoder::reset_state` resets in place** rather than building a new decoder, so it no longer allocates. It still decodes exactly as a new decoder does.
- **The Ogg reader refuses a stream whose comment header does not finish its page**, as RFC 7845 §3 requires and libopusfile enforces. That page boundary is where `rewind` returns to.
- **The Ogg reader caps a reassembled packet at 16 MiB.** A hostile chain of continued pages could previously grow the reader's buffer without limit; it is now refused as an invalid stream.
- `RangeCoder::shrink` checks its size preconditions in release builds.

## 0.2.1 — 2026-08-31

- **`Trim::keep_range`** returns the same cut as `keep`, as indices into the decoded PCM, for a playback path that has to hold its position across buffer fills — a borrowed slice cannot, and the trimmed length alone does not say where the audio starts. The README shows the pattern.

## 0.2.0 — 2026-08-31

- **`Trim` applies RFC 7845's pre-skip and end-trim to a decoded stream.** The documented decode recipe took only the pre-skip, leaving up to a frame of padding past the end of the audio on any file that carries an end-trim — which every `opusenc` file does. README, crate docs and `examples/decode.rs` now use it.
- **The documented encode recipe writes a gapless file.** It flushes the encoder's delay and states the final granule with `write_packet_with_duration`, which existed but appeared in no example. Previously the last few milliseconds of a clip never left the encoder. `tests/ogg_gapless.rs` pins the round trip at every rate.
- `OpusHead::decoder` builds a decoder carrying the header's channel count and output gain, the one of the two that is silent when it is missed.
- `MAX_PACKET_SAMPLES` sizes a decode buffer, the companion to `MAX_PACKET_BYTES`.
- `OggOpusWriter::granule`, so stating an end-trim is a subtraction rather than a derivation from a frame count.
- `OggPacket::new`, so code that consumes packets can be tested without muxing a stream.
- `OpusMSDecoder::streams` and `streams_mut`, mirroring the encoder. Without them a surround stream's declared output gain could not be applied at all, which RFC 7845 §5.1 asks a player to do whatever the mapping family.
- The reader documents rewinding for playback loops. There is still no seek.

## 0.1.0 — 2026-08-26

First release.

- Opus encoder and decoder (RFC 6716) covering all three coding modes — SILK, CELT and the hybrid of both — at 8, 12, 16, 24 and 48 kHz, mono and stereo, at every one of the nine Opus frame sizes.
- Ogg mux and demux (RFC 7845), so the crate reads and writes `.opus` files rather than only raw packets: `OpusHead`, `OpusTags`, page CRCs and granule positions.
- Multistream encoding and decoding, a repacketizer, packet inspection without decoding, and parallel encoding.
- No C, no FFI, no `build.rs` and no dependencies. Requires Rust 1.88.
