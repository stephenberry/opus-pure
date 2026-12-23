//! Encode a complete clip, including the audio still in the encoder at EOF.

use std::io::{Seek, Write};

use super::{MAX_PACKET_BYTES, OpusEncoder};
use crate::ogg::GRANULE_RATE;
use crate::{CafOpusWriter, Error, OggOpusWriter, OpusHead, OpusTags, Result};

impl OpusEncoder {
    /// Encode a complete slice of interleaved PCM to an Ogg Opus file.
    ///
    /// Each call starts a new stream with the current encoder settings. The
    /// input can be any number of samples per channel, including zero. An
    /// incomplete stereo pair is an [`Error::InvalidArgument`].
    ///
    /// This writes 20 ms packets, flushes the encoder's delay and trims the
    /// last packet so that decoding with [`Trim`](crate::Trim) at the input
    /// rate returns exactly the input length. It finishes the stream and
    /// returns the flushed sink. A write or flush error is returned to the
    /// caller, who should discard any partial file.
    ///
    /// ```
    /// use opus_pure::{Application, OpusEncoder};
    ///
    /// let mut encoder = OpusEncoder::new(48_000, 2, Application::Audio)?;
    /// encoder.bitrate_bps = 128_000;
    /// let pcm = vec![0.0f32; 48_137 * 2];
    /// let file = encoder.encode_ogg(&pcm, Vec::new())?;
    /// assert_eq!(&file[..4], b"OggS");
    /// # Ok::<(), opus_pure::Error>(())
    /// ```
    pub fn encode_ogg<W: Write>(&mut self, pcm: &[f32], sink: W) -> Result<W> {
        self.encode_ogg_with_tags(pcm, sink, OpusTags::new())
    }

    /// [`encode_ogg`](Self::encode_ogg) with a caller-supplied comment header.
    pub fn encode_ogg_with_tags<W: Write>(
        &mut self,
        pcm: &[f32],
        sink: W,
        tags: OpusTags,
    ) -> Result<W> {
        let head = self.start_clip(pcm.len())?;
        let mut writer = OggOpusWriter::with_tags(sink, head, tags)?;
        self.encode_clip(pcm, Self::encode, |packet, duration| {
            writer.write_packet_with_duration(packet, duration)
        })?;
        writer.finish()
    }

    /// [`encode_ogg`](Self::encode_ogg) for interleaved 16-bit PCM, with the
    /// input precision of [`encode_s16`](Self::encode_s16).
    pub fn encode_ogg_s16<W: Write>(&mut self, pcm: &[i16], sink: W) -> Result<W> {
        self.encode_ogg_s16_with_tags(pcm, sink, OpusTags::new())
    }

    /// [`encode_ogg_s16`](Self::encode_ogg_s16) with a caller-supplied comment header.
    pub fn encode_ogg_s16_with_tags<W: Write>(
        &mut self,
        pcm: &[i16],
        sink: W,
        tags: OpusTags,
    ) -> Result<W> {
        let head = self.start_clip(pcm.len())?;
        let mut writer = OggOpusWriter::with_tags(sink, head, tags)?;
        self.encode_clip(pcm, Self::encode_s16, |packet, duration| {
            writer.write_packet_with_duration(packet, duration)
        })?;
        writer.finish()
    }

    /// Encode a complete clip as in [`encode_ogg`](Self::encode_ogg), using
    /// [Core Audio Format](crate::caf). The sink must support seeking so the
    /// writer can fill in the chunk sizes.
    pub fn encode_caf<W: Write + Seek>(&mut self, pcm: &[f32], sink: W) -> Result<W> {
        let head = self.start_clip(pcm.len())?;
        let mut writer = CafOpusWriter::new(sink, head)?;
        self.encode_clip(pcm, Self::encode, |packet, duration| {
            writer.write_packet_with_duration(packet, duration)
        })?;
        writer.finish()
    }

    /// [`encode_caf`](Self::encode_caf) for interleaved 16-bit PCM, with the
    /// input precision of [`encode_s16`](Self::encode_s16).
    pub fn encode_caf_s16<W: Write + Seek>(&mut self, pcm: &[i16], sink: W) -> Result<W> {
        let head = self.start_clip(pcm.len())?;
        let mut writer = CafOpusWriter::new(sink, head)?;
        self.encode_clip(pcm, Self::encode_s16, |packet, duration| {
            writer.write_packet_with_duration(packet, duration)
        })?;
        writer.finish()
    }

    // Validate before the container writes its headers. Only an encoder
    // that has already seen audio needs its histories cleared.
    fn start_clip(&mut self, samples: usize) -> Result<OpusHead> {
        if !samples.is_multiple_of(self.channels()) {
            return Err(Error::InvalidArgument(
                "incomplete interleaved sample frame",
            ));
        }
        self.normalize_settings()?;
        if !self.first_frame {
            self.reset_state()?;
        }
        Ok(OpusHead::for_encoder(self, self.sample_rate() as u32))
    }

    fn encode_clip<T: Copy + Default>(
        &mut self,
        pcm: &[T],
        encode: impl Fn(&mut Self, &[T], usize, &mut [u8]) -> Result<usize>,
        mut write: impl FnMut(&[u8], u32) -> Result<()>,
    ) -> Result<()> {
        let frame = self.sample_rate() as usize / 50;
        let block = frame * self.channels();
        let mut packet = vec![0; MAX_PACKET_BYTES];
        let mut chunks = pcm.chunks_exact(block);
        for input in &mut chunks {
            let n = encode(self, input, frame, &mut packet)?;
            write(&packet[..n], GRANULE_RATE / 50)?;
        }

        // Only the tail needs copying. The encoder still holds its lookahead
        // even when the input ended on a packet boundary. Flush it with zeros
        // and count only the remaining audio plus that delay (RFC 7845 §4.4).
        // Convert one duration at a time so even a long clip fits on 32-bit.
        let tail = chunks.remainder();
        let mut remaining = tail.len() / self.channels() + self.lookahead();
        let ticks = GRANULE_RATE / self.sample_rate() as u32;
        let mut padded = vec![T::default(); block];
        padded[..tail.len()].copy_from_slice(tail);
        while remaining > 0 {
            let n = encode(self, &padded, frame, &mut packet)?;
            let duration = remaining.min(frame);
            write(&packet[..n], duration as u32 * ticks)?;
            remaining -= duration;
            if remaining > 0 {
                padded[..tail.len()].fill(T::default());
            }
        }
        Ok(())
    }
}
