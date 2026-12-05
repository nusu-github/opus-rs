//! Pure-Rust AIFF and AIFC (`NONE` BE, `sowt` LE) reader with exact IEEE-80 extended float decoder.

use std::io::{Read, Seek, SeekFrom};

use crate::container::riff_padded_chunk_size;
use crate::permute::permute_aiff_to_vorbis_in_place;
use crate::raw::decode_pcm_samples;
use crate::wav::{read_exact_checked, read_exact_incremental, read_exact_or_eof, skip_exact};
use crate::{AudioFormat, AudioInput, DspUtilError};

const MAX_IFF_CHUNKS: usize = 1024;
const MAX_CHANNELS: usize = 255;
const MAX_BUFFERED_SSND_BYTES: usize = 64 * 1024 * 1024;

/// Decodes an 80-bit big-endian IEEE-754 extended float (AIFF `COMM` sample rate) into `f64`,
/// matching `xiph/opus-tools/src/audio-in.c:read_IEEE80`.
pub fn decode_ieee80(buf: &[u8; 10]) -> f64 {
    let sign = (buf[0] & 0x80) != 0;
    let exp = i32::from(u16::from_be_bytes([buf[0], buf[1]]) & 0x7FFF);
    let hi = u32::from_be_bytes([buf[2], buf[3], buf[4], buf[5]]);
    let lo = u32::from_be_bytes([buf[6], buf[7], buf[8], buf[9]]);

    if exp == 0 && hi == 0 && lo == 0 {
        return if sign { -0.0 } else { 0.0 };
    }
    let mag = if exp == 32767 {
        if (hi & 0x7FFF_FFFF) != 0 || lo != 0 {
            f64::NAN
        } else {
            f64::INFINITY
        }
    } else {
        let mantissa = f64::from(hi) + f64::from(lo) * f64::from_bits(0x3DF0_0000_0000_0000);
        let shift = exp - 16383 - 31;
        if shift < -1074 {
            0.0
        } else if shift > 1023 {
            f64::INFINITY
        } else {
            mantissa * 2.0_f64.powi(shift)
        }
    };
    if sign {
        -mag
    } else {
        mag
    }
}

/// Options controlling [`AiffReader`] behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AiffReaderOptions {
    /// Permute 3..=6 channel AIFF frames into Vorbis/Opus Family 1 channel order on read.
    pub permute_to_vorbis: bool,
}

#[derive(Debug)]
enum AiffSource<R> {
    Stream(R),
    Buffered { data: Vec<u8>, pos: usize },
}

/// Streaming AIFF and AIFC (`NONE` big-endian, `sowt` little-endian) PCM reader.
#[derive(Debug)]
pub struct AiffReader<R> {
    source: AiffSource<R>,
    format: AudioFormat,
    options: AiffReaderOptions,
    big_endian: bool,
    bytes_per_sample: usize,
    remaining_frames: u64,
    scratch: Vec<u8>,
}

struct ParsedComm {
    channels: usize,
    total_frames: u64,
    bits_per_sample: u16,
    sample_rate: u32,
    big_endian: bool,
}

impl<R: Read> AiffReader<R> {
    /// Opens an AIFF/AIFC stream with default options (native AIFF channel order).
    pub fn open(reader: R) -> Result<Self, DspUtilError> {
        Self::open_with_options(reader, AiffReaderOptions::default())
    }

    /// Opens an AIFF/AIFC stream with explicit [`AiffReaderOptions`].
    ///
    /// Supports both standard `COMM`-before-`SSND` order (zero-copy streaming) and
    /// `SSND`-before-`COMM` order (up to 64 MiB bounded buffering on non-seekable streams).
    pub fn open_with_options(
        mut reader: R,
        options: AiffReaderOptions,
    ) -> Result<Self, DspUtilError> {
        let is_aifc = read_form_header(&mut reader)?;

        let mut comm: Option<ParsedComm> = None;
        let mut buffered_ssnd: Option<Vec<u8>> = None;

        for _ in 0..MAX_IFF_CHUNKS {
            let mut chunk_hdr = [0u8; 8];
            if !read_exact_or_eof(&mut reader, &mut chunk_hdr)? {
                break;
            }
            let chunk_id = [chunk_hdr[0], chunk_hdr[1], chunk_hdr[2], chunk_hdr[3]];
            let chunk_size =
                u32::from_be_bytes([chunk_hdr[4], chunk_hdr[5], chunk_hdr[6], chunk_hdr[7]]);

            if &chunk_id == b"COMM" {
                let parsed = read_comm_chunk(&mut reader, chunk_size, is_aifc)?;
                comm = Some(parsed);
                if buffered_ssnd.is_some() {
                    break;
                }
                continue;
            }

            if &chunk_id == b"SSND" {
                if chunk_size < 8 {
                    return Err(DspUtilError::MalformedHeader);
                }
                let mut ssnd_hdr = [0u8; 8];
                read_exact_checked(&mut reader, &mut ssnd_hdr)?;
                let offset = u32::from_be_bytes([ssnd_hdr[0], ssnd_hdr[1], ssnd_hdr[2], ssnd_hdr[3]]);
                let block_size =
                    u32::from_be_bytes([ssnd_hdr[4], ssnd_hdr[5], ssnd_hdr[6], ssnd_hdr[7]]);
                if block_size != 0 {
                    return Err(DspUtilError::UnsupportedFormat);
                }
                let data_len = u64::from(chunk_size)
                    .checked_sub(8)
                    .and_then(|v| v.checked_sub(u64::from(offset)))
                    .ok_or(DspUtilError::MalformedHeader)?;
                skip_exact(&mut reader, u64::from(offset))?;

                if let Some(c) = comm {
                    return Ok(Self::from_parts(
                        AiffSource::Stream(reader),
                        c,
                        data_len,
                        options,
                    ));
                }

                // SSND appeared before COMM on a non-seekable reader: buffer within strict cap
                // using incremental reads so truncated headers never pre-allocate 64 MiB.
                if data_len > MAX_BUFFERED_SSND_BYTES as u64 {
                    return Err(DspUtilError::UnsupportedFormat);
                }
                let pcm = read_exact_incremental(&mut reader, data_len as usize)?;
                if (chunk_size & 1) != 0 {
                    skip_exact(&mut reader, 1)?;
                }
                buffered_ssnd = Some(pcm);
                continue;
            }

            let padded =
                riff_padded_chunk_size(u64::from(chunk_size)).ok_or(DspUtilError::MalformedHeader)?;
            skip_exact(&mut reader, padded)?;
        }

        match (comm, buffered_ssnd) {
            (Some(c), Some(pcm)) => {
                let ssnd_data_len = pcm.len() as u64;
                Ok(Self::from_parts(
                    AiffSource::Buffered { data: pcm, pos: 0 },
                    c,
                    ssnd_data_len,
                    options,
                ))
            }
            _ => Err(DspUtilError::MalformedHeader),
        }
    }

    fn from_parts(
        source: AiffSource<R>,
        comm: ParsedComm,
        ssnd_data_len: u64,
        options: AiffReaderOptions,
    ) -> Self {
        let bytes_per_sample = usize::from(comm.bits_per_sample / 8);
        let frame_bytes = (comm.channels * bytes_per_sample) as u64;
        let max_ssnd_frames = ssnd_data_len / frame_bytes;
        let effective_frames = comm.total_frames.min(max_ssnd_frames);
        Self {
            source,
            format: AudioFormat {
                sample_rate: comm.sample_rate,
                channels: comm.channels,
                bits_per_sample: comm.bits_per_sample,
                total_samples: Some(effective_frames),
            },
            options,
            big_endian: comm.big_endian,
            bytes_per_sample,
            remaining_frames: effective_frames,
            scratch: Vec::new(),
        }
    }

    /// Returns `true` if sample bytes are big-endian (`AIFF` or `AIFC`/`NONE`),
    /// `false` if little-endian (`AIFC`/`sowt`).
    #[inline]
    pub fn is_big_endian(&self) -> bool {
        self.big_endian
    }
}

impl<R: Read + Seek> AiffReader<R> {
    /// Opens a seekable AIFF/AIFC stream, handling `SSND`-before-`COMM` without buffering PCM data.
    pub fn open_seekable(reader: R) -> Result<Self, DspUtilError> {
        Self::open_seekable_with_options(reader, AiffReaderOptions::default())
    }

    /// Opens a seekable AIFF/AIFC stream with explicit [`AiffReaderOptions`].
    pub fn open_seekable_with_options(
        mut reader: R,
        options: AiffReaderOptions,
    ) -> Result<Self, DspUtilError> {
        let is_aifc = read_form_header(&mut reader)?;

        let mut comm: Option<ParsedComm> = None;
        let mut ssnd_info: Option<(u64, u64)> = None;

        for _ in 0..MAX_IFF_CHUNKS {
            let mut chunk_hdr = [0u8; 8];
            if !read_exact_or_eof(&mut reader, &mut chunk_hdr)? {
                break;
            }
            let chunk_id = [chunk_hdr[0], chunk_hdr[1], chunk_hdr[2], chunk_hdr[3]];
            let chunk_size =
                u32::from_be_bytes([chunk_hdr[4], chunk_hdr[5], chunk_hdr[6], chunk_hdr[7]]);

            if &chunk_id == b"COMM" {
                comm = Some(read_comm_chunk(&mut reader, chunk_size, is_aifc)?);
                if ssnd_info.is_some() {
                    break;
                }
                continue;
            }

            if &chunk_id == b"SSND" {
                if chunk_size < 8 {
                    return Err(DspUtilError::MalformedHeader);
                }
                let mut ssnd_hdr = [0u8; 8];
                read_exact_checked(&mut reader, &mut ssnd_hdr)?;
                let offset = u32::from_be_bytes([ssnd_hdr[0], ssnd_hdr[1], ssnd_hdr[2], ssnd_hdr[3]]);
                let block_size =
                    u32::from_be_bytes([ssnd_hdr[4], ssnd_hdr[5], ssnd_hdr[6], ssnd_hdr[7]]);
                if block_size != 0 {
                    return Err(DspUtilError::UnsupportedFormat);
                }
                let data_len = u64::from(chunk_size)
                    .checked_sub(8)
                    .and_then(|v| v.checked_sub(u64::from(offset)))
                    .ok_or(DspUtilError::MalformedHeader)?;
                let pos_after_hdr = reader.stream_position()?;
                let pcm_pos = pos_after_hdr
                    .checked_add(u64::from(offset))
                    .ok_or(DspUtilError::MalformedHeader)?;
                ssnd_info = Some((pcm_pos, data_len));

                if comm.is_some() {
                    reader.seek(SeekFrom::Start(pcm_pos))?;
                    break;
                }
                let padded = riff_padded_chunk_size(u64::from(chunk_size))
                    .ok_or(DspUtilError::MalformedHeader)?;
                let skip_after_hdr = padded.saturating_sub(8);
                let next_pos = pos_after_hdr
                    .checked_add(skip_after_hdr)
                    .ok_or(DspUtilError::MalformedHeader)?;
                reader.seek(SeekFrom::Start(next_pos))?;
                continue;
            }

            let padded =
                riff_padded_chunk_size(u64::from(chunk_size)).ok_or(DspUtilError::MalformedHeader)?;
            let cur = reader.stream_position()?;
            let next = cur
                .checked_add(padded)
                .ok_or(DspUtilError::MalformedHeader)?;
            reader.seek(SeekFrom::Start(next))?;
        }

        let c = comm.ok_or(DspUtilError::MalformedHeader)?;
        let (pcm_pos, ssnd_data_len) = ssnd_info.ok_or(DspUtilError::MalformedHeader)?;
        reader.seek(SeekFrom::Start(pcm_pos))?;
        Ok(Self::from_parts(
            AiffSource::Stream(reader),
            c,
            ssnd_data_len,
            options,
        ))
    }
}

impl<R: Read> AudioInput for AiffReader<R> {
    fn format(&self) -> AudioFormat {
        self.format
    }

    /// Reads up to `buf.len() / channels` interleaved frames into `buf` and returns
    /// the number of frames read (`0` on EOF).
    fn read_f32(&mut self, buf: &mut [f32]) -> Result<usize, DspUtilError> {
        let ch = self.format.channels;
        let frame_bytes = ch * self.bytes_per_sample;
        let max_frames = (buf.len() / ch).min(self.remaining_frames as usize);
        if max_frames == 0 {
            return Ok(0);
        }

        let want_bytes = max_frames * frame_bytes;
        if self.scratch.len() < want_bytes {
            self.scratch.resize(want_bytes, 0);
        }

        let filled = match &mut self.source {
            AiffSource::Stream(reader) => {
                let mut got = 0usize;
                while got < want_bytes {
                    match reader.read(&mut self.scratch[got..want_bytes]) {
                        Ok(0) => break,
                        Ok(n) => got += n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(e) => return Err(DspUtilError::Io(e)),
                    }
                }
                got
            }
            AiffSource::Buffered { data, pos } => {
                let avail = data.len().saturating_sub(*pos);
                let take = avail.min(want_bytes);
                self.scratch[..take].copy_from_slice(&data[*pos..*pos + take]);
                *pos += take;
                take
            }
        };

        let frames = filled / frame_bytes;
        if frames == 0 {
            return Ok(0);
        }

        let total_samples = frames * ch;
        decode_pcm_samples(
            &self.scratch[..frames * frame_bytes],
            &mut buf[..total_samples],
            self.format.bits_per_sample,
            false,
            self.big_endian,
            false, // AIFF 8-bit PCM is signed!
        );

        if self.options.permute_to_vorbis {
            permute_aiff_to_vorbis_in_place(ch, &mut buf[..total_samples]);
        }

        self.remaining_frames = self.remaining_frames.saturating_sub(frames as u64);
        Ok(frames)
    }
}

fn read_form_header<R: Read>(reader: &mut R) -> Result<bool, DspUtilError> {
    let mut header = [0u8; 12];
    read_exact_checked(reader, &mut header)?;
    if &header[0..4] != b"FORM" {
        return Err(DspUtilError::MalformedHeader);
    }
    match &header[8..12] {
        b"AIFF" => Ok(false),
        b"AIFC" => Ok(true),
        _ => Err(DspUtilError::MalformedHeader),
    }
}

fn read_comm_chunk<R: Read>(
    reader: &mut R,
    chunk_size: u32,
    is_aifc: bool,
) -> Result<ParsedComm, DspUtilError> {
    let min_size = if is_aifc { 22 } else { 18 };
    if chunk_size < min_size {
        return Err(DspUtilError::MalformedHeader);
    }

    let to_read = (chunk_size as usize).min(22);
    let mut buf = [0u8; 22];
    read_exact_checked(reader, &mut buf[..to_read])?;
    let padded =
        riff_padded_chunk_size(u64::from(chunk_size)).ok_or(DspUtilError::MalformedHeader)?;
    skip_exact(reader, padded.saturating_sub(to_read as u64))?;

    let channels_i16 = i16::from_be_bytes([buf[0], buf[1]]);
    if channels_i16 <= 0 || (channels_i16 as usize) > MAX_CHANNELS {
        return Err(DspUtilError::InvalidChannels(channels_i16.max(0) as usize));
    }
    let channels = channels_i16 as usize;
    let total_frames = u64::from(u32::from_be_bytes([buf[2], buf[3], buf[4], buf[5]]));
    let sample_size_i16 = i16::from_be_bytes([buf[6], buf[7]]);
    if !matches!(sample_size_i16, 8 | 16 | 24) {
        return Err(DspUtilError::UnsupportedFormat);
    }
    let bits_per_sample = sample_size_i16 as u16;

    let rate_bytes: [u8; 10] = [
        buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15], buf[16], buf[17],
    ];
    let rate_f64 = decode_ieee80(&rate_bytes);
    if !rate_f64.is_finite() || rate_f64 < 1.0 || rate_f64 > (i32::MAX as f64) {
        return Err(DspUtilError::InvalidSampleRate(0));
    }
    let sample_rate = (rate_f64 + 0.5) as u32;

    let big_endian = if is_aifc {
        match &buf[18..22] {
            b"NONE" => true,
            b"sowt" => false,
            _ => return Err(DspUtilError::UnsupportedFormat),
        }
    } else {
        true
    };

    Ok(ParsedComm {
        channels,
        total_frames,
        bits_per_sample,
        sample_rate,
        big_endian,
    })
}
