//! Pure-Rust raw PCM reader (`8u`, `16`/`24` signed LE/BE, `32f` IEEE LE/BE) and writer.

use std::io::{Read, Write};

use crate::{AudioFormat, AudioInput, AudioOutput, DspUtilError};

const MIN_SAMPLE_RATE: u32 = 100;
const MAX_SAMPLE_RATE: u32 = 768_000;
const MAX_CHANNELS: usize = 255;

/// Configuration options for [`RawReader`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RawOptions {
    /// If `true`, interpret samples as 32-bit IEEE-754 floating point (`bits_per_sample` must be `32`).
    /// If `false`, interpret samples as integer PCM (`bits_per_sample` must be `8`, `16`, or `24`).
    pub is_float: bool,
    /// If `true`, interpret multi-byte samples as big-endian; otherwise little-endian.
    pub big_endian: bool,
}

/// Streaming reader for headerless raw PCM audio.
#[derive(Debug)]
pub struct RawReader<R> {
    reader: R,
    format: AudioFormat,
    options: RawOptions,
    bytes_per_sample: usize,
    frames_read: u64,
    scratch: Vec<u8>,
}

impl<R: Read> RawReader<R> {
    /// Opens a raw PCM reader with default options (little-endian integer PCM, `8`/`16`/`24`-bit).
    pub fn open(reader: R, format: AudioFormat) -> Result<Self, DspUtilError> {
        Self::open_with_options(reader, format, RawOptions::default())
    }

    /// Opens a raw PCM reader with explicit [`RawOptions`] (`is_float`, `big_endian`).
    pub fn open_with_options(
        reader: R,
        format: AudioFormat,
        options: RawOptions,
    ) -> Result<Self, DspUtilError> {
        if format.channels == 0 || format.channels > MAX_CHANNELS {
            return Err(DspUtilError::InvalidChannels(format.channels));
        }
        if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&format.sample_rate) {
            return Err(DspUtilError::InvalidSampleRate(format.sample_rate));
        }
        if options.is_float {
            if format.bits_per_sample != 32 {
                return Err(DspUtilError::UnsupportedFormat);
            }
        } else if !matches!(format.bits_per_sample, 8 | 16 | 24) {
            return Err(DspUtilError::UnsupportedFormat);
        }

        let bytes_per_sample = usize::from(format.bits_per_sample / 8);
        Ok(Self {
            reader,
            format,
            options,
            bytes_per_sample,
            frames_read: 0,
            scratch: Vec::new(),
        })
    }

    /// Returns the configured [`RawOptions`].
    #[inline]
    pub fn options(&self) -> RawOptions {
        self.options
    }

    /// Consumes the reader and returns the underlying `R`.
    pub fn into_inner(self) -> R {
        self.reader
    }
}

impl<R: Read> AudioInput for RawReader<R> {
    fn format(&self) -> AudioFormat {
        self.format
    }

    /// Reads up to `buf.len() / channels` interleaved frames into `buf` and returns
    /// the number of frames read (`0` on EOF).
    fn read_f32(&mut self, buf: &mut [f32]) -> Result<usize, DspUtilError> {
        let ch = self.format.channels;
        let mut max_frames = buf.len() / ch;
        if max_frames == 0 {
            return Ok(0);
        }
        if let Some(total) = self.format.total_samples {
            let rem = total.saturating_sub(self.frames_read);
            if rem == 0 {
                return Ok(0);
            }
            max_frames = max_frames.min(rem as usize);
        }

        let frame_bytes = ch * self.bytes_per_sample;
        let max_bytes = max_frames * frame_bytes;
        if self.scratch.len() < max_bytes {
            self.scratch.resize(max_bytes, 0);
        }

        let mut filled = 0usize;
        while filled < max_bytes {
            match self.reader.read(&mut self.scratch[filled..max_bytes]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(DspUtilError::Io(e)),
            }
        }

        let frames = filled / frame_bytes;
        if frames == 0 {
            return Ok(0);
        }

        let total_samples = frames * ch;
        decode_pcm_samples(
            &self.scratch[..frames * frame_bytes],
            &mut buf[..total_samples],
            self.format.bits_per_sample,
            self.options.is_float,
            self.options.big_endian,
            true,
        );

        self.frames_read += frames as u64;
        Ok(frames)
    }
}

/// Decodes packed PCM bytes into normalized `f32` samples.
///
/// - 8-bit: unsigned `[0..=255]` when `unsigned_8bit` is `true` (WAV/raw), signed `i8` when `false` (AIFF).
/// - 16-bit: signed LE/BE divided by `32768.0`.
/// - 24-bit: signed LE/BE divided by `8388608.0`.
/// - 32-bit float: IEEE-754 LE/BE `f32`.
pub(crate) fn decode_pcm_samples(
    src: &[u8],
    dst: &mut [f32],
    bits_per_sample: u16,
    is_float: bool,
    big_endian: bool,
    unsigned_8bit: bool,
) {
    if is_float {
        for (&b, out) in src.as_chunks::<4>().0.iter().zip(dst.iter_mut()) {
            *out = if big_endian {
                f32::from_be_bytes(b)
            } else {
                f32::from_le_bytes(b)
            };
        }
        return;
    }

    match bits_per_sample {
        8 => {
            if unsigned_8bit {
                for (&b, out) in src.iter().zip(dst.iter_mut()) {
                    *out = ((i32::from(b) - 128) as f32) * (1.0f32 / 128.0f32);
                }
            } else {
                for (&b, out) in src.iter().zip(dst.iter_mut()) {
                    *out = (f32::from(b as i8)) * (1.0f32 / 128.0f32);
                }
            }
        }
        16 => {
            for (&b, out) in src.as_chunks::<2>().0.iter().zip(dst.iter_mut()) {
                let s = if big_endian {
                    i16::from_be_bytes(b)
                } else {
                    i16::from_le_bytes(b)
                };
                *out = f32::from(s) * (1.0f32 / 32768.0f32);
            }
        }
        24 => {
            for (&chunk, out) in src.as_chunks::<3>().0.iter().zip(dst.iter_mut()) {
                let raw_u32 = if big_endian {
                    (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2])
                } else {
                    u32::from(chunk[0]) | (u32::from(chunk[1]) << 8) | (u32::from(chunk[2]) << 16)
                };
                let signed = ((raw_u32 << 8) as i32) >> 8;
                *out = (signed as f32) * (1.0f32 / 8_388_608.0f32);
            }
        }
        _ => {}
    }
}

/// Streaming writer for headerless little-endian raw PCM (`i16` or IEEE `f32`).
#[derive(Debug)]
pub struct RawWriter<W> {
    writer: W,
    scratch: Vec<u8>,
}

impl<W: Write> RawWriter<W> {
    /// Creates a new `RawWriter` wrapping `writer`.
    pub fn new(writer: W) -> Result<Self, DspUtilError> {
        Ok(Self {
            writer,
            scratch: Vec::new(),
        })
    }

    /// Consumes the writer and returns the inner `W` after flushing.
    pub fn into_inner(mut self) -> Result<W, DspUtilError> {
        self.writer.flush()?;
        Ok(self.writer)
    }
}

impl<W: Write> AudioOutput for RawWriter<W> {
    fn write_f32(&mut self, buf: &[f32]) -> Result<(), DspUtilError> {
        self.scratch.clear();
        self.scratch.reserve(buf.len() * 4);
        for &s in buf {
            self.scratch.extend_from_slice(&s.to_le_bytes());
        }
        self.writer.write_all(&self.scratch)?;
        Ok(())
    }

    fn write_i16(&mut self, buf: &[i16]) -> Result<(), DspUtilError> {
        self.scratch.clear();
        self.scratch.reserve(buf.len() * 2);
        for &s in buf {
            self.scratch.extend_from_slice(&s.to_le_bytes());
        }
        self.writer.write_all(&self.scratch)?;
        Ok(())
    }

    fn finalize(mut self) -> Result<(), DspUtilError> {
        self.writer.flush()?;
        Ok(())
    }
}
