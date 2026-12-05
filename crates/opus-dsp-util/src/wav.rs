//! Pure-Rust streaming WAV / RF64 (`ds64`) / `WAVEFORMATEXTENSIBLE` reader and writer.

use std::io::{Read, Seek, SeekFrom, Write};

use crate::container::{
    parse_ds64_header, riff_padded_chunk_size, wav_channel_mask, wav_data_length_plausible,
    Ds64Header, WAV_IEEE_GUID, WAV_PCM_GUID,
};
use crate::dither::quantize_i16_no_dither;
use crate::permute::{permute_vorbis_to_wav_in_place, permute_wav_to_vorbis_in_place, wav_permute_inverse};
use crate::raw::decode_pcm_samples;
use crate::{AudioFormat, AudioInput, AudioOutput, DspUtilError};

const WAVE_FORMAT_PCM: u16 = 0x0001;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const MAX_RIFF_CHUNKS: usize = 1024;
const MAX_CHANNELS: usize = 255;

/// Options controlling [`WavReader`] behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WavReaderOptions {
    /// Ignore the RIFF `data` chunk length and read PCM frames until EOF.
    pub ignore_length: bool,
    /// Permute 3..=8 channel WAV frames into Vorbis/Opus Family 1 channel order on read.
    pub permute_to_vorbis: bool,
}

/// Streaming RIFF/WAV and EBU Tech 3306 RF64 reader supporting 8u/16/24-bit PCM,
/// 32-bit IEEE float, and 40-byte `WAVEFORMATEXTENSIBLE`.
#[derive(Debug)]
pub struct WavReader<R> {
    reader: R,
    format: AudioFormat,
    options: WavReaderOptions,
    is_float: bool,
    is_extensible: bool,
    channel_mask: Option<u32>,
    valid_bits_per_sample: u16,
    bytes_per_sample: usize,
    remaining_bytes: Option<u64>,
    scratch: Vec<u8>,
}

impl<R: Read> WavReader<R> {
    /// Opens a WAV/RF64 stream with default options (native WAV channel order, auto-implausible length fallback).
    pub fn open(reader: R) -> Result<Self, DspUtilError> {
        Self::open_with_options(reader, WavReaderOptions::default())
    }

    /// Opens a WAV/RF64 stream with explicit [`WavReaderOptions`].
    pub fn open_with_options(
        mut reader: R,
        options: WavReaderOptions,
    ) -> Result<Self, DspUtilError> {
        let mut header = [0u8; 12];
        read_exact_checked(&mut reader, &mut header)?;

        let is_rf64 = match &header[0..4] {
            b"RIFF" => false,
            b"RF64" => true,
            _ => return Err(DspUtilError::MalformedHeader),
        };
        if &header[8..12] != b"WAVE" {
            return Err(DspUtilError::MalformedHeader);
        }

        let mut ds64: Option<Ds64Header> = None;
        let mut ds64_table: Vec<([u8; 4], u64)> = Vec::new();
        let mut parsed_fmt: Option<ParsedWavFmt> = None;

        for _ in 0..MAX_RIFF_CHUNKS {
            let mut chunk_hdr = [0u8; 8];
            if !read_exact_or_eof(&mut reader, &mut chunk_hdr)? {
                return Err(DspUtilError::MalformedHeader);
            }
            let chunk_id = [chunk_hdr[0], chunk_hdr[1], chunk_hdr[2], chunk_hdr[3]];
            let chunk_size_u32 =
                u32::from_le_bytes([chunk_hdr[4], chunk_hdr[5], chunk_hdr[6], chunk_hdr[7]]);

            if &chunk_id == b"ds64" && is_rf64 {
                if chunk_size_u32 < 28 {
                    return Err(DspUtilError::MalformedHeader);
                }
                let mut ds64_buf = [0u8; 28];
                read_exact_checked(&mut reader, &mut ds64_buf)?;
                let hdr = parse_ds64_header(&ds64_buf)?;
                let mut consumed: u64 = 28;

                let table_entries = (hdr.table_length as usize).min(64);
                for _ in 0..table_entries {
                    if consumed + 12 > u64::from(chunk_size_u32) {
                        return Err(DspUtilError::MalformedHeader);
                    }
                    let mut entry = [0u8; 12];
                    read_exact_checked(&mut reader, &mut entry)?;
                    let id = [entry[0], entry[1], entry[2], entry[3]];
                    let sz = u64::from_le_bytes([
                        entry[4], entry[5], entry[6], entry[7], entry[8], entry[9], entry[10],
                        entry[11],
                    ]);
                    ds64_table.push((id, sz));
                    consumed += 12;
                }

                let padded = riff_padded_chunk_size(u64::from(chunk_size_u32))
                    .ok_or(DspUtilError::MalformedHeader)?;
                skip_exact(&mut reader, padded.saturating_sub(consumed))?;
                ds64 = Some(hdr);
                continue;
            }

            if &chunk_id == b"fmt " {
                if chunk_size_u32 < 16 {
                    return Err(DspUtilError::MalformedHeader);
                }
                let to_read = (chunk_size_u32 as usize).min(64);
                let mut fmt_buf = [0u8; 64];
                read_exact_checked(&mut reader, &mut fmt_buf[..to_read])?;
                let padded = riff_padded_chunk_size(u64::from(chunk_size_u32))
                    .ok_or(DspUtilError::MalformedHeader)?;
                skip_exact(&mut reader, padded.saturating_sub(to_read as u64))?;

                parsed_fmt = Some(parse_fmt_chunk(&fmt_buf[..to_read], chunk_size_u32)?);
                continue;
            }

            if &chunk_id == b"data" {
                let fmt = parsed_fmt.ok_or(DspUtilError::MalformedHeader)?;
                let frame_bytes = (fmt.channels as u64) * (fmt.bytes_per_sample as u64);

                let (remaining_bytes, total_samples) = if options.ignore_length {
                    (None, None)
                } else if is_rf64 && chunk_size_u32 == 0xFFFF_FFFF {
                    if let Some(hdr) = ds64 {
                        if hdr.data_size > 0 {
                            (Some(hdr.data_size), Some(hdr.data_size / frame_bytes))
                        } else {
                            (None, None)
                        }
                    } else {
                        (None, None)
                    }
                } else if wav_data_length_plausible(
                    chunk_size_u32,
                    fmt.channels as u16,
                    fmt.bytes_per_sample as u16,
                ) {
                    let bytes = u64::from(chunk_size_u32);
                    (Some(bytes), Some(bytes / frame_bytes))
                } else {
                    (None, None)
                };

                return Ok(Self {
                    reader,
                    format: AudioFormat {
                        sample_rate: fmt.sample_rate,
                        channels: fmt.channels,
                        bits_per_sample: fmt.bits_per_sample,
                        total_samples,
                    },
                    options,
                    is_float: fmt.is_float,
                    is_extensible: fmt.is_extensible,
                    channel_mask: fmt.channel_mask,
                    valid_bits_per_sample: fmt.valid_bits_per_sample,
                    bytes_per_sample: fmt.bytes_per_sample,
                    remaining_bytes,
                    scratch: Vec::new(),
                });
            }

            // Skip unknown chunk safely (honoring RF64 64-bit override + 2-byte alignment)
            let effective_len = if is_rf64 && chunk_size_u32 == 0xFFFF_FFFF {
                ds64_table
                    .iter()
                    .find(|(id, _)| *id == chunk_id)
                    .map(|(_, sz)| *sz)
                    .ok_or(DspUtilError::MalformedHeader)?
            } else {
                u64::from(chunk_size_u32)
            };
            let padded =
                riff_padded_chunk_size(effective_len).ok_or(DspUtilError::MalformedHeader)?;
            skip_exact(&mut reader, padded)?;
        }

        Err(DspUtilError::MalformedHeader)
    }

    /// Returns the `dwChannelMask` if this WAV used `WAVEFORMATEXTENSIBLE`.
    #[inline]
    pub fn channel_mask(&self) -> Option<u32> {
        self.channel_mask
    }

    /// Returns `true` if the WAV stores IEEE-754 floating-point samples.
    #[inline]
    pub fn is_float(&self) -> bool {
        self.is_float
    }

    /// Returns `true` if the WAV header used `WAVEFORMATEXTENSIBLE` (`0xFFFE`).
    #[inline]
    pub fn is_extensible(&self) -> bool {
        self.is_extensible
    }

    /// Returns `wValidBitsPerSample` (equals `bits_per_sample` for non-extensible WAV).
    #[inline]
    pub fn valid_bits_per_sample(&self) -> u16 {
        self.valid_bits_per_sample
    }

    /// Consumes the reader and returns the underlying `R`.
    pub fn into_inner(self) -> R {
        self.reader
    }
}

impl<R: Read> AudioInput for WavReader<R> {
    fn format(&self) -> AudioFormat {
        self.format
    }

    /// Reads up to `buf.len() / channels` interleaved frames into `buf` and returns
    /// the number of frames read (`0` on EOF).
    fn read_f32(&mut self, buf: &mut [f32]) -> Result<usize, DspUtilError> {
        let ch = self.format.channels;
        let frame_bytes = ch * self.bytes_per_sample;
        let mut max_frames = buf.len() / ch;
        if max_frames == 0 {
            return Ok(0);
        }
        if let Some(rem) = self.remaining_bytes {
            let rem_frames = (rem / frame_bytes as u64) as usize;
            if rem_frames == 0 {
                return Ok(0);
            }
            max_frames = max_frames.min(rem_frames);
        }

        let want_bytes = max_frames * frame_bytes;
        if self.scratch.len() < want_bytes {
            self.scratch.resize(want_bytes, 0);
        }

        let mut filled = 0usize;
        while filled < want_bytes {
            match self.reader.read(&mut self.scratch[filled..want_bytes]) {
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
        let consumed_bytes = frames * frame_bytes;
        if let Some(rem) = self.remaining_bytes.as_mut() {
            *rem = rem.saturating_sub(consumed_bytes as u64);
        }

        let total_samples = frames * ch;
        decode_pcm_samples(
            &self.scratch[..consumed_bytes],
            &mut buf[..total_samples],
            self.format.bits_per_sample,
            self.is_float,
            false,
            true,
        );

        if self.options.permute_to_vorbis {
            permute_wav_to_vorbis_in_place(ch, &mut buf[..total_samples]);
        }

        Ok(frames)
    }
}

struct ParsedWavFmt {
    sample_rate: u32,
    channels: usize,
    bits_per_sample: u16,
    valid_bits_per_sample: u16,
    bytes_per_sample: usize,
    is_float: bool,
    is_extensible: bool,
    channel_mask: Option<u32>,
}

fn parse_fmt_chunk(buf: &[u8], declared_size: u32) -> Result<ParsedWavFmt, DspUtilError> {
    if buf.len() < 16 {
        return Err(DspUtilError::MalformedHeader);
    }
    let format_tag = u16::from_le_bytes([buf[0], buf[1]]);
    let channels = usize::from(u16::from_le_bytes([buf[2], buf[3]]));
    let sample_rate = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
    let block_align = u16::from_le_bytes([buf[12], buf[13]]);
    let bits_per_sample = u16::from_le_bytes([buf[14], buf[15]]);

    if channels == 0 || channels > MAX_CHANNELS {
        return Err(DspUtilError::InvalidChannels(channels));
    }
    if sample_rate == 0 || sample_rate > i32::MAX as u32 {
        return Err(DspUtilError::InvalidSampleRate(sample_rate));
    }
    if block_align == 0 {
        return Err(DspUtilError::MalformedHeader);
    }

    let (is_float, is_extensible, channel_mask, valid_bits) = match format_tag {
        WAVE_FORMAT_PCM => {
            if !matches!(bits_per_sample, 8 | 16 | 24) {
                return Err(DspUtilError::UnsupportedFormat);
            }
            (false, false, None, bits_per_sample)
        }
        WAVE_FORMAT_IEEE_FLOAT => {
            if bits_per_sample != 32 {
                return Err(DspUtilError::UnsupportedFormat);
            }
            (true, false, None, 32)
        }
        WAVE_FORMAT_EXTENSIBLE => {
            if declared_size < 40 || buf.len() < 40 {
                return Err(DspUtilError::MalformedHeader);
            }
            let cb_size = u16::from_le_bytes([buf[16], buf[17]]);
            if cb_size < 22 {
                return Err(DspUtilError::MalformedHeader);
            }
            let raw_valid = u16::from_le_bytes([buf[18], buf[19]]);
            let mask = u32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]);
            let guid = &buf[24..40];

            let is_fp = if guid == WAV_PCM_GUID {
                if !matches!(bits_per_sample, 8 | 16 | 24) {
                    return Err(DspUtilError::UnsupportedFormat);
                }
                false
            } else if guid == WAV_IEEE_GUID {
                if bits_per_sample != 32 {
                    return Err(DspUtilError::UnsupportedFormat);
                }
                true
            } else {
                return Err(DspUtilError::UnsupportedFormat);
            };
            let valid = if raw_valid == 0 || raw_valid > bits_per_sample {
                bits_per_sample
            } else {
                raw_valid
            };
            (is_fp, true, Some(mask), valid)
        }
        _ => return Err(DspUtilError::UnsupportedFormat),
    };

    Ok(ParsedWavFmt {
        sample_rate,
        channels,
        bits_per_sample,
        valid_bits_per_sample: valid_bits,
        bytes_per_sample: usize::from(bits_per_sample / 8),
        is_float,
        is_extensible,
        channel_mask,
    })
}

/// Options controlling [`WavWriter`] header generation and channel ordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavWriterOptions {
    /// Emit 32-bit IEEE floating-point samples (`WAVEFORMATEXTENSIBLE` + `WAV_IEEE_GUID`).
    pub is_float: bool,
    /// Opus channel mapping family (`1` for standard Vorbis surround 1..=8ch; `0` or `255` otherwise).
    pub mapping_family: u8,
    /// Explicit `dwChannelMask` override (when `None`, derived from `wav_channel_mask(mapping_family, channels)`).
    pub channel_mask: Option<u32>,
    /// Permute 3..=8 channel frames from Vorbis/Opus Family 1 order into WAV order on write.
    pub permute_from_vorbis: bool,
    /// Force emitting a 40-byte `WAVEFORMATEXTENSIBLE` header even for 1–2ch 16-bit PCM.
    pub force_extensible: bool,
}

impl Default for WavWriterOptions {
    fn default() -> Self {
        Self {
            is_float: false,
            mapping_family: 1,
            channel_mask: None,
            permute_from_vorbis: false,
            force_extensible: false,
        }
    }
}

/// Streaming RIFF/WAV writer supporting 16-bit PCM, 24-bit PCM, 32-bit IEEE float,
/// `WAVEFORMATEXTENSIBLE`, non-seekable `0xFFFF_FFFF` pipes, and seekable size backpatching.
#[derive(Debug)]
pub struct WavWriter<W> {
    writer: W,
    format: AudioFormat,
    options: WavWriterOptions,
    fmt_size: u32,
    bytes_written: u64,
    scratch: Vec<u8>,
    f32_tmp: Vec<f32>,
    i16_tmp: Vec<i16>,
}

impl<W: Write> WavWriter<W> {
    /// Creates a new `WavWriter` using default options derived from `format`
    /// (`is_float = format.bits_per_sample == 32`).
    pub fn new(writer: W, format: AudioFormat) -> Result<Self, DspUtilError> {
        let opts = WavWriterOptions {
            is_float: format.bits_per_sample == 32,
            mapping_family: if (1..=8).contains(&format.channels) {
                1
            } else {
                255
            },
            ..WavWriterOptions::default()
        };
        Self::with_options(writer, format, opts)
    }

    /// Creates a new `WavWriter` with explicit [`WavWriterOptions`] and immediately writes
    /// the RIFF/WAVE header (with `0xFFFF_FFFF` streaming sizes until [`Self::finalize_seekable`]).
    pub fn with_options(
        mut writer: W,
        mut format: AudioFormat,
        options: WavWriterOptions,
    ) -> Result<Self, DspUtilError> {
        if format.channels == 0 || format.channels > MAX_CHANNELS {
            return Err(DspUtilError::InvalidChannels(format.channels));
        }
        if format.sample_rate == 0 || format.sample_rate > i32::MAX as u32 {
            return Err(DspUtilError::InvalidSampleRate(format.sample_rate));
        }
        if options.is_float {
            format.bits_per_sample = 32;
        } else if !matches!(format.bits_per_sample, 16 | 24) {
            return Err(DspUtilError::UnsupportedFormat);
        }

        let ch = format.channels;
        let bits = format.bits_per_sample;
        let bytes_per_sample = u32::from(bits / 8);
        let block_align = (ch as u16)
            .checked_mul(bits / 8)
            .ok_or(DspUtilError::MalformedHeader)?;
        let byte_rate = format
            .sample_rate
            .checked_mul(u32::from(block_align))
            .ok_or(DspUtilError::MalformedHeader)?;

        let extensible = options.force_extensible
            || options.is_float
            || bits == 24
            || (options.mapping_family == 1 && (3..=8).contains(&ch));
        let fmt_size: u32 = if extensible { 40 } else { 16 };
        let mask = options
            .channel_mask
            .unwrap_or_else(|| wav_channel_mask(options.mapping_family, ch));

        let mut hdr = Vec::with_capacity(28 + fmt_size as usize);
        hdr.extend_from_slice(b"RIFF");
        hdr.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        hdr.extend_from_slice(b"WAVE");
        hdr.extend_from_slice(b"fmt ");
        hdr.extend_from_slice(&fmt_size.to_le_bytes());

        let tag = if extensible {
            WAVE_FORMAT_EXTENSIBLE
        } else {
            WAVE_FORMAT_PCM
        };
        hdr.extend_from_slice(&tag.to_le_bytes());
        hdr.extend_from_slice(&(ch as u16).to_le_bytes());
        hdr.extend_from_slice(&format.sample_rate.to_le_bytes());
        hdr.extend_from_slice(&byte_rate.to_le_bytes());
        hdr.extend_from_slice(&block_align.to_le_bytes());
        hdr.extend_from_slice(&bits.to_le_bytes());

        if extensible {
            hdr.extend_from_slice(&22u16.to_le_bytes());
            hdr.extend_from_slice(&bits.to_le_bytes());
            hdr.extend_from_slice(&mask.to_le_bytes());
            if options.is_float {
                hdr.extend_from_slice(&WAV_IEEE_GUID);
            } else {
                hdr.extend_from_slice(&WAV_PCM_GUID);
            }
        }

        hdr.extend_from_slice(b"data");
        hdr.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());

        let _ = bytes_per_sample;
        writer.write_all(&hdr)?;

        Ok(Self {
            writer,
            format,
            options,
            fmt_size,
            bytes_written: 0,
            scratch: Vec::new(),
            f32_tmp: Vec::new(),
            i16_tmp: Vec::new(),
        })
    }

    /// Total PCM payload bytes written so far.
    #[inline]
    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// Configured output [`AudioFormat`].
    #[inline]
    pub fn format(&self) -> AudioFormat {
        self.format
    }

    /// Flushes and returns the underlying writer without seeking (keeps streaming `0xFFFF_FFFF` sizes).
    pub fn into_inner(mut self) -> Result<W, DspUtilError> {
        self.writer.flush()?;
        Ok(self.writer)
    }
}

impl<W: Write + Seek> WavWriter<W> {
    /// Finalizes a seekable WAV output by backpatching exact `RIFF` and `data` chunk sizes.
    pub fn finalize_seekable(mut self) -> Result<W, DspUtilError> {
        self.writer.flush()?;
        let audio_size = self.bytes_written;
        let overhead = 20u64 + u64::from(self.fmt_size);
        if audio_size < u64::from(u32::MAX) - overhead {
            let riff_size = (audio_size + overhead) as u32;
            self.writer.seek(SeekFrom::Start(4))?;
            self.writer.write_all(&riff_size.to_le_bytes())?;
        }
        if audio_size < u64::from(u32::MAX) {
            let data_size = audio_size as u32;
            let data_size_offset = 24u64 + u64::from(self.fmt_size);
            self.writer.seek(SeekFrom::Start(data_size_offset))?;
            self.writer.write_all(&data_size.to_le_bytes())?;
        }
        self.writer.flush()?;
        Ok(self.writer)
    }
}

impl<W: Write> AudioOutput for WavWriter<W> {
    fn write_f32(&mut self, buf: &[f32]) -> Result<(), DspUtilError> {
        let ch = self.format.channels;
        if !buf.len().is_multiple_of(ch) {
            return Err(DspUtilError::MalformedHeader);
        }

        let need_perm = self.options.permute_from_vorbis && (3..=8).contains(&ch) && ch != 4;
        let samples: &[f32] = if need_perm {
            self.f32_tmp.clear();
            self.f32_tmp.extend_from_slice(buf);
            permute_vorbis_to_wav_in_place(ch, &mut self.f32_tmp);
            &self.f32_tmp
        } else {
            buf
        };

        self.scratch.clear();
        if self.options.is_float {
            self.scratch.reserve(samples.len() * 4);
            for &s in samples {
                self.scratch.extend_from_slice(&s.to_le_bytes());
            }
        } else if self.format.bits_per_sample == 16 {
            self.i16_tmp.resize(samples.len(), 0);
            quantize_i16_no_dither(samples, &mut self.i16_tmp)?;
            self.scratch.reserve(self.i16_tmp.len() * 2);
            for &s in &self.i16_tmp {
                self.scratch.extend_from_slice(&s.to_le_bytes());
            }
        } else {
            // 24-bit signed LE PCM
            self.scratch.reserve(samples.len() * 3);
            for &x in samples {
                let scaled = if x.is_nan() {
                    0.0f32
                } else {
                    (x * 8_388_608.0f32).clamp(-8_388_608.0f32, 8_388_607.0f32)
                };
                let v = scaled.round_ties_even() as i32;
                let b = v.to_le_bytes();
                self.scratch.extend_from_slice(&b[0..3]);
            }
        }

        self.writer.write_all(&self.scratch)?;
        self.bytes_written += self.scratch.len() as u64;
        Ok(())
    }

    fn write_i16(&mut self, buf: &[i16]) -> Result<(), DspUtilError> {
        let ch = self.format.channels;
        if !buf.len().is_multiple_of(ch) {
            return Err(DspUtilError::MalformedHeader);
        }

        let need_perm = self.options.permute_from_vorbis && (3..=8).contains(&ch) && ch != 4;
        let samples: &[i16] = if need_perm {
            let inv = wav_permute_inverse(ch)?;
            self.i16_tmp.clear();
            self.i16_tmp.resize(buf.len(), 0);
            for (dst_frame, src_frame) in self
                .i16_tmp
                .chunks_exact_mut(ch)
                .zip(buf.chunks_exact(ch))
            {
                for (dst_c, &src_c) in inv.iter().enumerate() {
                    dst_frame[dst_c] = src_frame[src_c];
                }
            }
            &self.i16_tmp
        } else {
            buf
        };

        self.scratch.clear();
        if self.options.is_float {
            self.scratch.reserve(samples.len() * 4);
            for &s in samples {
                let f = f32::from(s) * (1.0f32 / 32768.0f32);
                self.scratch.extend_from_slice(&f.to_le_bytes());
            }
        } else if self.format.bits_per_sample == 16 {
            self.scratch.reserve(samples.len() * 2);
            for &s in samples {
                self.scratch.extend_from_slice(&s.to_le_bytes());
            }
        } else {
            // 24-bit signed LE PCM
            self.scratch.reserve(samples.len() * 3);
            for &s in samples {
                let v = i32::from(s) << 8;
                let b = v.to_le_bytes();
                self.scratch.extend_from_slice(&b[0..3]);
            }
        }

        self.writer.write_all(&self.scratch)?;
        self.bytes_written += self.scratch.len() as u64;
        Ok(())
    }

    fn finalize(mut self) -> Result<(), DspUtilError> {
        self.writer.flush()?;
        Ok(())
    }
}

pub(crate) fn read_exact_checked<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<(), DspUtilError> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => return Err(DspUtilError::MalformedHeader),
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(DspUtilError::Io(e)),
        }
    }
    Ok(())
}

pub(crate) fn read_exact_or_eof<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<bool, DspUtilError> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => {
                if filled == 0 {
                    return Ok(false);
                }
                return Err(DspUtilError::MalformedHeader);
            }
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(DspUtilError::Io(e)),
        }
    }
    Ok(true)
}

pub(crate) fn read_exact_incremental<R: Read>(
    reader: &mut R,
    exact_len: usize,
) -> Result<Vec<u8>, DspUtilError> {
    const CHUNK_SIZE: usize = 4096;
    let mut out = Vec::with_capacity(exact_len.min(CHUNK_SIZE));
    let mut chunk = [0u8; CHUNK_SIZE];
    while out.len() < exact_len {
        let want = (exact_len - out.len()).min(CHUNK_SIZE);
        match reader.read(&mut chunk[..want]) {
            Ok(0) => return Err(DspUtilError::MalformedHeader),
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(DspUtilError::Io(e)),
        }
    }
    Ok(out)
}

pub(crate) fn skip_exact<R: Read>(reader: &mut R, mut count: u64) -> Result<(), DspUtilError> {
    let mut sink = [0u8; 4096];
    while count > 0 {
        let step = count.min(sink.len() as u64) as usize;
        match reader.read(&mut sink[..step]) {
            Ok(0) => return Err(DspUtilError::MalformedHeader),
            Ok(n) => count -= n as u64,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(DspUtilError::Io(e)),
        }
    }
    Ok(())
}
