//! 100% pure-Rust, zero-dependency RFC 9639 native FLAC (`fLaC`) and Ogg-FLAC (`OggS` + `\x7fFLAC`)
//! decoder with strict CRC-8, CRC-16, Ogg CRC-32, metadata extraction (`STREAMINFO`, `VORBIS_COMMENT`,
//! `PICTURE`), ReplayGain -> R128 conversion, and optional RFC 1321 MD5 verification.

use std::io::Read;

use crate::flac_framing::{
    decode_flac_utf8, flac_crc16, flac_crc8, parse_flac_streaminfo, FlacStreamInfo,
};
use crate::permute::permute_wav_to_vorbis_in_place;
use crate::r128::{convert_replaygain_tags, ReplayGainConversion};
use crate::wav::{read_exact_checked, read_exact_incremental, skip_exact};
use crate::{AudioFormat, AudioInput, DspUtilError};

const MAX_METADATA_BLOCKS: usize = 256;
const MAX_OGG_PACKET_BYTES: usize = 16 * 1024 * 1024;
const MAX_FLAC_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// Parsed RFC 9639 `METADATA_BLOCK_PICTURE` (block type 6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlacPicture {
    pub picture_type: u32,
    pub mime_type: String,
    pub description: String,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub colors: u32,
    pub data: Vec<u8>,
}

/// Options controlling [`FlacReader`] behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FlacReaderOptions {
    /// Permute 3..=8 channel FLAC frames into Vorbis/Opus Family 1 order on read.
    pub permute_to_vorbis: bool,
    /// Verify the decoded PCM stream against `STREAMINFO.md5_signature` upon reaching EOF.
    pub verify_md5: bool,
}

#[derive(Debug)]
enum FlacTransport<R> {
    Native {
        reader: R,
        buf: Vec<u8>,
        pos: usize,
        eof: bool,
    },
    Ogg {
        demuxer: OggPacketReader<R>,
    },
}

/// Pure-Rust streaming decoder for native FLAC (`fLaC`) and Ogg-FLAC (`OggS` + `\x7fFLAC`).
#[derive(Debug)]
pub struct FlacReader<R> {
    transport: FlacTransport<R>,
    stream_info: FlacStreamInfo,
    format: AudioFormat,
    options: FlacReaderOptions,
    is_ogg: bool,
    vendor: Option<String>,
    comments: Vec<(String, String)>,
    pictures: Vec<FlacPicture>,
    raw_pictures: Vec<Vec<u8>>,
    decoded_buf: Vec<f32>,
    decoded_pos: usize,
    md5: Option<Md5Hasher>,
    md5_verified: bool,
    finished: bool,
}

impl<R: Read> FlacReader<R> {
    /// Opens a native FLAC or Ogg-FLAC stream with default options (native FLAC channel order).
    pub fn open(reader: R) -> Result<Self, DspUtilError> {
        Self::open_with_options(reader, FlacReaderOptions::default())
    }

    /// Opens a native FLAC or Ogg-FLAC stream with explicit [`FlacReaderOptions`].
    pub fn open_with_options(
        mut reader: R,
        options: FlacReaderOptions,
    ) -> Result<Self, DspUtilError> {
        let mut magic = [0u8; 4];
        read_exact_checked(&mut reader, &mut magic)?;

        if &magic == b"OggS" {
            Self::open_ogg_flac(reader, magic, options)
        } else if &magic == b"fLaC" {
            Self::open_native_flac(reader, options)
        } else if &magic[0..3] == b"ID3" {
            // Skip optional leading ID3v2 tag before "fLaC"
            let mut rest = [0u8; 6];
            read_exact_checked(&mut reader, &mut rest)?;
            let s0 = rest[2];
            let s1 = rest[3];
            let s2 = rest[4];
            let s3 = rest[5];
            if ((s0 | s1 | s2 | s3) & 0x80) != 0 {
                return Err(DspUtilError::MalformedHeader);
            }
            let payload_len: u64 = (u64::from(s0) << 21)
                | (u64::from(s1) << 14)
                | (u64::from(s2) << 7)
                | u64::from(s3);
            skip_exact(&mut reader, payload_len)?;
            let mut flac_magic = [0u8; 4];
            read_exact_checked(&mut reader, &mut flac_magic)?;
            if &flac_magic != b"fLaC" {
                return Err(DspUtilError::MalformedHeader);
            }
            Self::open_native_flac(reader, options)
        } else {
            Err(DspUtilError::MalformedHeader)
        }
    }

    fn open_native_flac(
        mut reader: R,
        options: FlacReaderOptions,
    ) -> Result<Self, DspUtilError> {
        let mut stream_info: Option<FlacStreamInfo> = None;
        let mut vendor: Option<String> = None;
        let mut comments: Vec<(String, String)> = Vec::new();
        let mut pictures: Vec<FlacPicture> = Vec::new();
        let mut raw_pictures: Vec<Vec<u8>> = Vec::new();

        for block_idx in 0..MAX_METADATA_BLOCKS {
            let mut hdr = [0u8; 4];
            read_exact_checked(&mut reader, &mut hdr)?;
            let is_last = (hdr[0] & 0x80) != 0;
            let block_type = hdr[0] & 0x7F;
            let block_len =
                (usize::from(hdr[1]) << 16) | (usize::from(hdr[2]) << 8) | usize::from(hdr[3]);

            if block_type == 127 {
                return Err(DspUtilError::MalformedHeader);
            }
            if block_idx == 0 && block_type != 0 {
                return Err(DspUtilError::MalformedHeader);
            }

            match block_type {
                0 => {
                    if block_len != 34 {
                        return Err(DspUtilError::MalformedHeader);
                    }
                    let mut payload = [0u8; 34];
                    read_exact_checked(&mut reader, &mut payload)?;
                    stream_info = Some(parse_flac_streaminfo(&payload)?);
                }
                4 => {
                    let payload = read_exact_incremental(&mut reader, block_len)?;
                    parse_vorbis_comment_block(&payload, &mut vendor, &mut comments)?;
                }
                6 => {
                    let payload = read_exact_incremental(&mut reader, block_len)?;
                    let pic = parse_flac_picture_block(&payload)?;
                    pictures.push(pic);
                    raw_pictures.push(payload);
                }
                _ => {
                    skip_exact(&mut reader, block_len as u64)?;
                }
            }

            if is_last {
                break;
            }
            if block_idx + 1 == MAX_METADATA_BLOCKS {
                return Err(DspUtilError::MalformedHeader);
            }
        }

        let info = stream_info.ok_or(DspUtilError::MalformedHeader)?;
        Ok(Self::build(
            FlacTransport::Native {
                reader,
                buf: Vec::new(),
                pos: 0,
                eof: false,
            },
            info,
            options,
            false,
            vendor,
            comments,
            pictures,
            raw_pictures,
        ))
    }

    fn open_ogg_flac(
        reader: R,
        first_four: [u8; 4],
        options: FlacReaderOptions,
    ) -> Result<Self, DspUtilError> {
        let mut demuxer = OggPacketReader::new(reader, first_four);
        let bos = demuxer.next_packet()?.ok_or(DspUtilError::MalformedHeader)?;
        // RFC 9639 §10.1 BOS mapping packet: 51 bytes
        if bos.len() < 51 {
            return Err(DspUtilError::MalformedHeader);
        }
        if &bos[0..5] != b"\x7fFLAC" || bos[5] != 1 || &bos[9..13] != b"fLaC" {
            return Err(DspUtilError::MalformedHeader);
        }
        let num_extra_headers = u16::from_be_bytes([bos[7], bos[8]]) as usize;
        let is_last_bos = (bos[13] & 0x80) != 0;
        let bos_block_type = bos[13] & 0x7F;
        let bos_block_len =
            (usize::from(bos[14]) << 16) | (usize::from(bos[15]) << 8) | usize::from(bos[16]);
        if bos_block_type != 0 || bos_block_len != 34 {
            return Err(DspUtilError::MalformedHeader);
        }
        let info = parse_flac_streaminfo(&bos[17..51])?;

        let mut vendor: Option<String> = None;
        let mut comments: Vec<(String, String)> = Vec::new();
        let mut pictures: Vec<FlacPicture> = Vec::new();
        let mut raw_pictures: Vec<Vec<u8>> = Vec::new();

        if !is_last_bos {
            let max_packets = if num_extra_headers == 0 {
                MAX_METADATA_BLOCKS
            } else {
                num_extra_headers.min(MAX_METADATA_BLOCKS)
            };
            let mut saw_last = false;
            for _ in 0..max_packets {
                let pkt = demuxer.next_packet()?.ok_or(DspUtilError::MalformedHeader)?;
                if pkt.len() < 4 {
                    return Err(DspUtilError::MalformedHeader);
                }
                let is_last = (pkt[0] & 0x80) != 0;
                let block_type = pkt[0] & 0x7F;
                let block_len = (usize::from(pkt[1]) << 16)
                    | (usize::from(pkt[2]) << 8)
                    | usize::from(pkt[3]);
                if block_type == 127 || 4 + block_len > pkt.len() {
                    return Err(DspUtilError::MalformedHeader);
                }
                let payload = &pkt[4..4 + block_len];
                match block_type {
                    4 => parse_vorbis_comment_block(payload, &mut vendor, &mut comments)?,
                    6 => {
                        let pic = parse_flac_picture_block(payload)?;
                        pictures.push(pic);
                        raw_pictures.push(payload.to_vec());
                    }
                    _ => {}
                }
                if is_last {
                    saw_last = true;
                    break;
                }
            }
            if !saw_last {
                return Err(DspUtilError::MalformedHeader);
            }
        }

        Ok(Self::build(
            FlacTransport::Ogg { demuxer },
            info,
            options,
            true,
            vendor,
            comments,
            pictures,
            raw_pictures,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        transport: FlacTransport<R>,
        stream_info: FlacStreamInfo,
        options: FlacReaderOptions,
        is_ogg: bool,
        vendor: Option<String>,
        comments: Vec<(String, String)>,
        pictures: Vec<FlacPicture>,
        raw_pictures: Vec<Vec<u8>>,
    ) -> Self {
        let total_samples = if stream_info.total_samples > 0 {
            Some(stream_info.total_samples)
        } else {
            None
        };
        let format = AudioFormat {
            sample_rate: stream_info.sample_rate,
            channels: usize::from(stream_info.channels),
            bits_per_sample: u16::from(stream_info.bits_per_sample),
            total_samples,
        };
        let md5 = if options.verify_md5 && stream_info.md5_signature != [0u8; 16] {
            Some(Md5Hasher::new())
        } else {
            None
        };
        Self {
            transport,
            stream_info,
            format,
            options,
            is_ogg,
            vendor,
            comments,
            pictures,
            raw_pictures,
            decoded_buf: Vec::new(),
            decoded_pos: 0,
            md5,
            md5_verified: false,
            finished: false,
        }
    }

    /// Returns the parsed `STREAMINFO` metadata block.
    #[inline]
    pub fn stream_info(&self) -> FlacStreamInfo {
        self.stream_info
    }

    /// Returns the Vorbis comment vendor string, if present.
    #[inline]
    pub fn vendor(&self) -> Option<&str> {
        self.vendor.as_deref()
    }

    /// Returns all parsed Vorbis comments as `(KEY, VALUE)` pairs.
    #[inline]
    pub fn comments(&self) -> &[(String, String)] {
        &self.comments
    }

    /// Returns all parsed `METADATA_BLOCK_PICTURE` entries.
    #[inline]
    pub fn pictures(&self) -> &[FlacPicture] {
        &self.pictures
    }

    /// Returns raw binary `METADATA_BLOCK_PICTURE` block payloads (RFC 7845 compatible).
    #[inline]
    pub fn raw_pictures(&self) -> &[Vec<u8>] {
        &self.raw_pictures
    }

    /// Returns `true` if the input was packaged in an Ogg-FLAC container.
    #[inline]
    pub fn is_ogg_flac(&self) -> bool {
        self.is_ogg
    }

    /// Converts ReplayGain tags found in the FLAC Vorbis comments into Opus EBU R128 Q7.8 gains.
    pub fn replaygain_to_r128(&self) -> ReplayGainConversion {
        convert_replaygain_tags(&self.comments)
    }

    fn decode_next_frame(&mut self) -> Result<bool, DspUtilError> {
        if self.finished {
            return Ok(false);
        }

        let channels_i64 = match &mut self.transport {
            FlacTransport::Ogg { demuxer } => match demuxer.next_packet()? {
                None => {
                    self.finish_stream()?;
                    return Ok(false);
                }
                Some(pkt) => {
                    if pkt.is_empty() {
                        self.finish_stream()?;
                        return Ok(false);
                    }
                    let (frame, consumed) = decode_flac_frame(&pkt, &self.stream_info)?;
                    if consumed != pkt.len() {
                        return Err(DspUtilError::MalformedHeader);
                    }
                    frame
                }
            },
            FlacTransport::Native {
                reader,
                buf,
                pos,
                eof,
            } => {
                // Compact consumed bytes
                if *pos > 0 {
                    buf.drain(..*pos);
                    *pos = 0;
                }
                // Ensure we have enough data buffered to parse a frame
                loop {
                    if !*eof && buf.len() < 65_536 {
                        let old_len = buf.len();
                        buf.resize(old_len + 65_536, 0);
                        let n = read_some(reader, &mut buf[old_len..])?;
                        buf.truncate(old_len + n);
                        if n == 0 {
                            *eof = true;
                        }
                    }
                    if buf.is_empty() {
                        self.finish_stream()?;
                        return Ok(false);
                    }
                    match decode_flac_frame_streaming(buf, &self.stream_info, *eof) {
                        Ok(FrameDecodeStatus::Complete(frame, consumed)) => {
                            *pos = consumed;
                            break frame;
                        }
                        Ok(FrameDecodeStatus::NeedMoreData) => {
                            if *eof || buf.len() >= MAX_FLAC_FRAME_BYTES {
                                return Err(DspUtilError::MalformedHeader);
                            }
                            let old_len = buf.len();
                            buf.resize(old_len + 65_536, 0);
                            let n = read_some(reader, &mut buf[old_len..])?;
                            buf.truncate(old_len + n);
                            if n == 0 {
                                *eof = true;
                            }
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
        };

        let ch = channels_i64.channels;
        let bs = channels_i64.blocksize;
        let bps = channels_i64.bits_per_sample;

        // Feed unpermuted interleaved LE bytes into MD5 hasher if enabled
        if let Some(md5) = self.md5.as_mut() {
            let sample_bytes = usize::from(bps.div_ceil(8));
            let mut tmp = Vec::with_capacity(bs * ch * sample_bytes);
            for i in 0..bs {
                for ch_samples in channels_i64.samples.iter().take(ch) {
                    let le = ch_samples[i].to_le_bytes();
                    tmp.extend_from_slice(&le[..sample_bytes]);
                }
            }
            md5.update(&tmp);
        }

        // Convert to normalized interleaved f32
        let scale = 1.0f32 / ((1u64 << (bps - 1)) as f32);
        self.decoded_buf.clear();
        self.decoded_buf.resize(bs * ch, 0.0f32);
        for (i, frame_out) in self.decoded_buf.chunks_exact_mut(ch).enumerate().take(bs) {
            for (dst, ch_samples) in frame_out.iter_mut().zip(channels_i64.samples.iter().take(ch)) {
                *dst = (ch_samples[i] as f32) * scale;
            }
        }
        if self.options.permute_to_vorbis {
            permute_wav_to_vorbis_in_place(ch, &mut self.decoded_buf);
        }
        self.decoded_pos = 0;
        Ok(true)
    }

    fn finish_stream(&mut self) -> Result<(), DspUtilError> {
        self.finished = true;
        if !self.md5_verified {
            self.md5_verified = true;
            if let Some(md5) = self.md5.take() {
                let digest = md5.finalize();
                if digest != self.stream_info.md5_signature {
                    return Err(DspUtilError::MalformedHeader);
                }
            }
        }
        Ok(())
    }
}

impl<R: Read> AudioInput for FlacReader<R> {
    fn format(&self) -> AudioFormat {
        self.format
    }

    /// Reads up to `buf.len() / channels` interleaved frames into `buf` and returns
    /// the number of frames read (`0` on EOF).
    fn read_f32(&mut self, buf: &mut [f32]) -> Result<usize, DspUtilError> {
        let ch = self.format.channels;
        let max_frames = buf.len() / ch;
        if max_frames == 0 {
            return Ok(0);
        }

        let mut written_frames = 0usize;
        while written_frames < max_frames {
            let avail_samples = self.decoded_buf.len().saturating_sub(self.decoded_pos);
            if avail_samples == 0 {
                if !self.decode_next_frame()? {
                    break;
                }
                continue;
            }
            let avail_frames = avail_samples / ch;
            let take_frames = (max_frames - written_frames).min(avail_frames);
            let take_samples = take_frames * ch;
            let dst_off = written_frames * ch;
            buf[dst_off..dst_off + take_samples]
                .copy_from_slice(&self.decoded_buf[self.decoded_pos..self.decoded_pos + take_samples]);
            self.decoded_pos += take_samples;
            written_frames += take_frames;
        }

        Ok(written_frames)
    }
}

fn read_some<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<usize, DspUtilError> {
    loop {
        match reader.read(buf) {
            Ok(n) => return Ok(n),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(DspUtilError::Io(e)),
        }
    }
}

// ---------------------------------------------------------------------------
// Metadata Block Parsers
// ---------------------------------------------------------------------------

fn parse_vorbis_comment_block(
    payload: &[u8],
    vendor_out: &mut Option<String>,
    comments_out: &mut Vec<(String, String)>,
) -> Result<(), DspUtilError> {
    if payload.len() < 4 {
        return Err(DspUtilError::MalformedHeader);
    }
    let vendor_len = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]) as usize;
    let mut pos = 4usize;
    if pos.checked_add(vendor_len).is_none_or(|end| end > payload.len()) {
        return Err(DspUtilError::MalformedHeader);
    }
    let vendor_str = std::str::from_utf8(&payload[pos..pos + vendor_len])
        .map_err(|_| DspUtilError::MalformedHeader)?
        .to_owned();
    *vendor_out = Some(vendor_str);
    pos += vendor_len;

    if pos + 4 > payload.len() {
        return Err(DspUtilError::MalformedHeader);
    }
    let count = u32::from_le_bytes([
        payload[pos],
        payload[pos + 1],
        payload[pos + 2],
        payload[pos + 3],
    ]) as usize;
    pos += 4;

    // Each comment needs at least 4 bytes for its length prefix
    if count > (payload.len() - pos) / 4 {
        return Err(DspUtilError::MalformedHeader);
    }

    for _ in 0..count {
        if pos + 4 > payload.len() {
            return Err(DspUtilError::MalformedHeader);
        }
        let len = u32::from_le_bytes([
            payload[pos],
            payload[pos + 1],
            payload[pos + 2],
            payload[pos + 3],
        ]) as usize;
        pos += 4;
        if pos.checked_add(len).is_none_or(|end| end > payload.len()) {
            return Err(DspUtilError::MalformedHeader);
        }
        let entry = std::str::from_utf8(&payload[pos..pos + len])
            .map_err(|_| DspUtilError::MalformedHeader)?;
        pos += len;
        if let Some((k, v)) = entry.split_once('=') {
            comments_out.push((k.to_owned(), v.to_owned()));
        }
    }
    Ok(())
}

fn parse_flac_picture_block(payload: &[u8]) -> Result<FlacPicture, DspUtilError> {
    let mut pos = 0usize;
    let read_u32 = |p: &mut usize| -> Result<u32, DspUtilError> {
        if *p + 4 > payload.len() {
            return Err(DspUtilError::MalformedHeader);
        }
        let v = u32::from_be_bytes([
            payload[*p],
            payload[*p + 1],
            payload[*p + 2],
            payload[*p + 3],
        ]);
        *p += 4;
        Ok(v)
    };

    let picture_type = read_u32(&mut pos)?;
    let mime_len = read_u32(&mut pos)? as usize;
    if pos.checked_add(mime_len).is_none_or(|e| e > payload.len()) {
        return Err(DspUtilError::MalformedHeader);
    }
    let mime_type = std::str::from_utf8(&payload[pos..pos + mime_len])
        .map_err(|_| DspUtilError::MalformedHeader)?
        .to_owned();
    pos += mime_len;

    let desc_len = read_u32(&mut pos)? as usize;
    if pos.checked_add(desc_len).is_none_or(|e| e > payload.len()) {
        return Err(DspUtilError::MalformedHeader);
    }
    let description = std::str::from_utf8(&payload[pos..pos + desc_len])
        .map_err(|_| DspUtilError::MalformedHeader)?
        .to_owned();
    pos += desc_len;

    let width = read_u32(&mut pos)?;
    let height = read_u32(&mut pos)?;
    let depth = read_u32(&mut pos)?;
    let colors = read_u32(&mut pos)?;
    let data_len = read_u32(&mut pos)? as usize;
    if pos.checked_add(data_len).is_none_or(|e| e > payload.len()) {
        return Err(DspUtilError::MalformedHeader);
    }
    let data = payload[pos..pos + data_len].to_vec();

    Ok(FlacPicture {
        picture_type,
        mime_type,
        description,
        width,
        height,
        depth,
        colors,
        data,
    })
}

// ---------------------------------------------------------------------------
// RFC 9639 Frame & Subframe Decoder
// ---------------------------------------------------------------------------

struct DecodedFrame {
    channels: usize,
    blocksize: usize,
    bits_per_sample: u8,
    samples: Vec<Vec<i64>>,
}

enum FrameDecodeStatus {
    Complete(DecodedFrame, usize),
    NeedMoreData,
}

#[derive(Clone, Copy)]
enum ChannelAssignment {
    Independent(usize),
    LeftSide,
    RightSide,
    MidSide,
}

fn decode_flac_frame(
    data: &[u8],
    info: &FlacStreamInfo,
) -> Result<(DecodedFrame, usize), DspUtilError> {
    match decode_flac_frame_streaming(data, info, true)? {
        FrameDecodeStatus::Complete(f, n) => Ok((f, n)),
        FrameDecodeStatus::NeedMoreData => Err(DspUtilError::MalformedHeader),
    }
}

fn decode_flac_frame_streaming(
    data: &[u8],
    info: &FlacStreamInfo,
    at_eof: bool,
) -> Result<FrameDecodeStatus, DspUtilError> {
    if data.len() < 7 {
        return if at_eof {
            Err(DspUtilError::MalformedHeader)
        } else {
            Ok(FrameDecodeStatus::NeedMoreData)
        };
    }

    // Sync code 0xFFF8 (fixed) or 0xFFF9 (variable)
    if data[0] != 0xFF || (data[1] & 0xFE) != 0xF8 {
        return Err(DspUtilError::MalformedHeader);
    }
    let variable_blocksize = (data[1] & 0x01) != 0;

    let bs_code = data[2] >> 4;
    let sr_code = data[2] & 0x0F;
    let ch_code = data[3] >> 4;
    let bps_code = (data[3] >> 1) & 0x07;
    if (data[3] & 0x01) != 0 {
        return Err(DspUtilError::MalformedHeader);
    }

    let channel_assignment = match ch_code {
        0..=7 => ChannelAssignment::Independent(usize::from(ch_code) + 1),
        8 => ChannelAssignment::LeftSide,
        9 => ChannelAssignment::RightSide,
        10 => ChannelAssignment::MidSide,
        _ => return Err(DspUtilError::MalformedHeader),
    };
    let channels = match channel_assignment {
        ChannelAssignment::Independent(c) => c,
        ChannelAssignment::LeftSide | ChannelAssignment::RightSide | ChannelAssignment::MidSide => 2,
    };
    if channels != usize::from(info.channels) {
        return Err(DspUtilError::MalformedHeader);
    }

    let bits_per_sample: u8 = match bps_code {
        0 => info.bits_per_sample,
        1 => 8,
        2 => 12,
        4 => 16,
        5 => 20,
        6 => 24,
        7 => 32,
        _ => return Err(DspUtilError::MalformedHeader),
    };

    if bs_code == 0 || sr_code == 15 {
        return Err(DspUtilError::MalformedHeader);
    }

    // UTF-8 coded frame or sample number at data[4..]
    if !at_eof && data.len() < 16 {
        return Ok(FrameDecodeStatus::NeedMoreData);
    }
    let (_coded_num, utf8_len) = decode_flac_utf8(&data[4..], variable_blocksize)?;
    let mut hdr_pos = 4 + utf8_len;

    let blocksize: usize = match bs_code {
        1 => 192,
        2..=5 => 576usize << (bs_code - 2),
        6 => {
            if hdr_pos + 1 > data.len() {
                return need_or_err(at_eof);
            }
            let v = usize::from(data[hdr_pos]) + 1;
            hdr_pos += 1;
            v
        }
        7 => {
            if hdr_pos + 2 > data.len() {
                return need_or_err(at_eof);
            }
            let v = usize::from(u16::from_be_bytes([data[hdr_pos], data[hdr_pos + 1]])) + 1;
            hdr_pos += 2;
            v
        }
        8..=15 => 256usize << (bs_code - 8),
        _ => return Err(DspUtilError::MalformedHeader),
    };
    if blocksize == 0 || blocksize > 65_535 {
        return Err(DspUtilError::MalformedHeader);
    }

    let _sample_rate: u32 = match sr_code {
        0 => info.sample_rate,
        1 => 88_200,
        2 => 176_400,
        3 => 192_000,
        4 => 8_000,
        5 => 16_000,
        6 => 22_050,
        7 => 24_000,
        8 => 32_000,
        9 => 44_100,
        10 => 48_000,
        11 => 96_000,
        12 => {
            if hdr_pos + 1 > data.len() {
                return need_or_err(at_eof);
            }
            let v = u32::from(data[hdr_pos]) * 1000;
            hdr_pos += 1;
            v
        }
        13 => {
            if hdr_pos + 2 > data.len() {
                return need_or_err(at_eof);
            }
            let v = u32::from(u16::from_be_bytes([data[hdr_pos], data[hdr_pos + 1]]));
            hdr_pos += 2;
            v
        }
        14 => {
            if hdr_pos + 2 > data.len() {
                return need_or_err(at_eof);
            }
            let v = u32::from(u16::from_be_bytes([data[hdr_pos], data[hdr_pos + 1]])) * 10;
            hdr_pos += 2;
            v
        }
        _ => return Err(DspUtilError::MalformedHeader),
    };

    if hdr_pos + 1 > data.len() {
        return need_or_err(at_eof);
    }
    let expected_crc8 = data[hdr_pos];
    let computed_crc8 = flac_crc8(&data[..hdr_pos]);
    if computed_crc8 != expected_crc8 {
        return Err(DspUtilError::MalformedHeader);
    }
    hdr_pos += 1;

    // Decode subframes
    let mut br = BitReader::new(data, hdr_pos);
    let mut samples = Vec::with_capacity(channels);

    for ch_idx in 0..channels {
        let is_side = matches!(
            (channel_assignment, ch_idx),
            (ChannelAssignment::LeftSide | ChannelAssignment::MidSide, 1)
                | (ChannelAssignment::RightSide, 0)
        );
        let sub_bps = u32::from(bits_per_sample) + u32::from(is_side);
        let ch_samples = match decode_subframe(&mut br, blocksize, sub_bps) {
            Ok(s) => s,
            Err(BitErr::UnexpectedEof) => return need_or_err(at_eof),
            Err(BitErr::Malformed) => return Err(DspUtilError::MalformedHeader),
        };
        samples.push(ch_samples);
    }

    // Zero-pad alignment to byte boundary
    match br.align_to_byte_zero() {
        Ok(()) => {}
        Err(BitErr::UnexpectedEof) => return need_or_err(at_eof),
        Err(BitErr::Malformed) => return Err(DspUtilError::MalformedHeader),
    }

    let crc16_pos = br.byte_pos();
    if crc16_pos + 2 > data.len() {
        return need_or_err(at_eof);
    }
    let expected_crc16 = u16::from_be_bytes([data[crc16_pos], data[crc16_pos + 1]]);
    let computed_crc16 = flac_crc16(&data[..crc16_pos]);
    if computed_crc16 != expected_crc16 {
        return Err(DspUtilError::MalformedHeader);
    }

    // Stereo decorrelation
    match channel_assignment {
        ChannelAssignment::Independent(_) => {}
        ChannelAssignment::LeftSide => {
            let (left_slice, right_slice) = samples.split_at_mut(1);
            for i in 0..blocksize {
                right_slice[0][i] = left_slice[0][i].wrapping_sub(right_slice[0][i]);
            }
        }
        ChannelAssignment::RightSide => {
            let (left_slice, right_slice) = samples.split_at_mut(1);
            for i in 0..blocksize {
                left_slice[0][i] = left_slice[0][i].wrapping_add(right_slice[0][i]);
            }
        }
        ChannelAssignment::MidSide => {
            let (left_slice, right_slice) = samples.split_at_mut(1);
            for i in 0..blocksize {
                let side = right_slice[0][i];
                let mid = (left_slice[0][i].wrapping_shl(1)) | (side & 1);
                left_slice[0][i] = mid.wrapping_add(side) >> 1;
                right_slice[0][i] = mid.wrapping_sub(side) >> 1;
            }
        }
    }

    Ok(FrameDecodeStatus::Complete(
        DecodedFrame {
            channels,
            blocksize,
            bits_per_sample,
            samples,
        },
        crc16_pos + 2,
    ))
}

#[inline]
fn need_or_err(at_eof: bool) -> Result<FrameDecodeStatus, DspUtilError> {
    if at_eof {
        Err(DspUtilError::MalformedHeader)
    } else {
        Ok(FrameDecodeStatus::NeedMoreData)
    }
}

#[derive(Debug, Clone, Copy)]
enum BitErr {
    UnexpectedEof,
    Malformed,
}

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_buf: u64,
    bits_in_buf: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8], start_byte: usize) -> Self {
        Self {
            data,
            byte_pos: start_byte,
            bit_buf: 0,
            bits_in_buf: 0,
        }
    }

    #[inline]
    fn fill(&mut self, needed: u32) -> Result<(), BitErr> {
        while self.bits_in_buf < needed {
            if self.byte_pos >= self.data.len() {
                return Err(BitErr::UnexpectedEof);
            }
            self.bit_buf = (self.bit_buf << 8) | u64::from(self.data[self.byte_pos]);
            self.byte_pos += 1;
            self.bits_in_buf += 8;
        }
        Ok(())
    }

    #[inline]
    fn read_u64(&mut self, n: u32) -> Result<u64, BitErr> {
        if n == 0 {
            return Ok(0);
        }
        if n > 56 {
            return Err(BitErr::Malformed);
        }
        self.fill(n)?;
        self.bits_in_buf -= n;
        let mask = (1u64 << n) - 1;
        Ok((self.bit_buf >> self.bits_in_buf) & mask)
    }

    #[inline]
    fn read_signed(&mut self, n: u32) -> Result<i64, BitErr> {
        if n == 0 {
            return Ok(0);
        }
        if n > 33 {
            return Err(BitErr::Malformed);
        }
        let u = self.read_u64(n)?;
        let shift = 64 - n;
        Ok(((u << shift) as i64) >> shift)
    }

    #[inline]
    fn read_unary(&mut self) -> Result<u64, BitErr> {
        let mut count = 0u64;
        loop {
            if self.bits_in_buf == 0 {
                if self.byte_pos >= self.data.len() {
                    return Err(BitErr::UnexpectedEof);
                }
                self.bit_buf = u64::from(self.data[self.byte_pos]);
                self.byte_pos += 1;
                self.bits_in_buf = 8;
            }
            let valid_mask = if self.bits_in_buf == 64 {
                u64::MAX
            } else {
                (1u64 << self.bits_in_buf) - 1
            };
            let bits = self.bit_buf & valid_mask;
            if bits == 0 {
                count = count.checked_add(u64::from(self.bits_in_buf)).ok_or(BitErr::Malformed)?;
                if count > 1_000_000 {
                    return Err(BitErr::Malformed);
                }
                self.bits_in_buf = 0;
            } else {
                let top_bit_idx = 63 - bits.leading_zeros();
                let zeros = self.bits_in_buf - 1 - top_bit_idx;
                count = count.checked_add(u64::from(zeros)).ok_or(BitErr::Malformed)?;
                self.bits_in_buf = top_bit_idx;
                return Ok(count);
            }
        }
    }

    fn align_to_byte_zero(&mut self) -> Result<(), BitErr> {
        let rem = self.bits_in_buf % 8;
        if rem != 0 {
            let pad = self.read_u64(rem)?;
            if pad != 0 {
                return Err(BitErr::Malformed);
            }
        }
        Ok(())
    }

    fn byte_pos(&self) -> usize {
        self.byte_pos - (self.bits_in_buf as usize / 8)
    }
}

fn decode_subframe(br: &mut BitReader<'_>, blocksize: usize, sub_bps: u32) -> Result<Vec<i64>, BitErr> {
    let hdr = br.read_u64(8)? as u8;
    if (hdr & 0x80) != 0 {
        return Err(BitErr::Malformed);
    }
    let sf_type = (hdr >> 1) & 0x3F;
    let has_wasted = (hdr & 0x01) != 0;

    let wasted = if has_wasted {
        let k = br.read_unary()?;
        let w = k.checked_add(1).ok_or(BitErr::Malformed)?;
        if w >= u64::from(sub_bps) {
            return Err(BitErr::Malformed);
        }
        w as u32
    } else {
        0
    };
    let eff_bps = sub_bps - wasted;

    let mut out = vec![0i64; blocksize];
    match sf_type {
        // CONSTANT
        0 => {
            let v = br.read_signed(eff_bps)?;
            out.fill(v);
        }
        // VERBATIM
        1 => {
            for slot in &mut out {
                *slot = br.read_signed(eff_bps)?;
            }
        }
        // FIXED (order 0..=4)
        8..=12 => {
            let order = usize::from(sf_type - 8);
            if order > blocksize {
                return Err(BitErr::Malformed);
            }
            for slot in out.iter_mut().take(order) {
                *slot = br.read_signed(eff_bps)?;
            }
            decode_residual(br, blocksize, order, &mut out)?;
            match order {
                0 => {}
                1 => {
                    for i in 1..blocksize {
                        out[i] = out[i].wrapping_add(out[i - 1]);
                    }
                }
                2 => {
                    for i in 2..blocksize {
                        let pred = out[i - 1].wrapping_mul(2).wrapping_sub(out[i - 2]);
                        out[i] = out[i].wrapping_add(pred);
                    }
                }
                3 => {
                    for i in 3..blocksize {
                        let pred = out[i - 1]
                            .wrapping_mul(3)
                            .wrapping_sub(out[i - 2].wrapping_mul(3))
                            .wrapping_add(out[i - 3]);
                        out[i] = out[i].wrapping_add(pred);
                    }
                }
                4 => {
                    for i in 4..blocksize {
                        let pred = out[i - 1]
                            .wrapping_mul(4)
                            .wrapping_sub(out[i - 2].wrapping_mul(6))
                            .wrapping_add(out[i - 3].wrapping_mul(4))
                            .wrapping_sub(out[i - 4]);
                        out[i] = out[i].wrapping_add(pred);
                    }
                }
                _ => return Err(BitErr::Malformed),
            }
        }
        // LPC (order 1..=32)
        32..=63 => {
            let order = usize::from(sf_type - 31);
            if order > blocksize {
                return Err(BitErr::Malformed);
            }
            for slot in out.iter_mut().take(order) {
                *slot = br.read_signed(eff_bps)?;
            }
            let prec_minus_1 = br.read_u64(4)? as u32;
            if prec_minus_1 == 15 {
                return Err(BitErr::Malformed);
            }
            let qlp_prec = prec_minus_1 + 1;
            let qlp_shift = br.read_signed(5)?;
            if qlp_shift < 0 {
                return Err(BitErr::Malformed);
            }
            let shift_u32 = qlp_shift as u32;
            let mut coefs = [0i64; 32];
            for slot in coefs.iter_mut().take(order) {
                *slot = br.read_signed(qlp_prec)?;
            }
            decode_residual(br, blocksize, order, &mut out)?;
            for i in order..blocksize {
                let mut sum: i64 = 0;
                for (j, &c) in coefs.iter().enumerate().take(order) {
                    sum = sum.wrapping_add(c.wrapping_mul(out[i - 1 - j]));
                }
                out[i] = out[i].wrapping_add(sum >> shift_u32);
            }
        }
        _ => return Err(BitErr::Malformed),
    }

    if wasted > 0 {
        for s in &mut out {
            *s = s.wrapping_shl(wasted);
        }
    }
    Ok(out)
}

fn decode_residual(
    br: &mut BitReader<'_>,
    blocksize: usize,
    predictor_order: usize,
    out: &mut [i64],
) -> Result<(), BitErr> {
    let method = br.read_u64(2)? as u8;
    let (param_bits, escape_code): (u32, u32) = match method {
        0 => (4, 15),
        1 => (5, 31),
        _ => return Err(BitErr::Malformed),
    };
    let part_order = br.read_u64(4)? as u32;
    let num_partitions = 1usize << part_order;
    if !blocksize.is_multiple_of(num_partitions) {
        return Err(BitErr::Malformed);
    }
    let part_samples = blocksize >> part_order;
    if part_samples < predictor_order {
        return Err(BitErr::Malformed);
    }

    let mut idx = predictor_order;
    for p in 0..num_partitions {
        let count = if p == 0 {
            part_samples - predictor_order
        } else {
            part_samples
        };
        let param = br.read_u64(param_bits)? as u32;
        if param == escape_code {
            let raw_bits = br.read_u64(5)? as u32;
            if raw_bits == 0 {
                for slot in &mut out[idx..idx + count] {
                    *slot = 0;
                }
            } else {
                for slot in &mut out[idx..idx + count] {
                    *slot = br.read_signed(raw_bits)?;
                }
            }
        } else {
            let max_q = if param >= 63 {
                return Err(BitErr::Malformed);
            } else {
                1u64 << (63 - param)
            };
            for slot in &mut out[idx..idx + count] {
                let q = br.read_unary()?;
                if q >= max_q {
                    return Err(BitErr::Malformed);
                }
                let rem = br.read_u64(param)?;
                let folded = (q << param) | rem;
                let signed = ((folded >> 1) as i64) ^ -((folded & 1) as i64);
                *slot = signed;
            }
        }
        idx += count;
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Zero-Dependency Ogg Page / Packet Demuxer with RFC 3533 CRC32 Verification
// ---------------------------------------------------------------------------

const OGG_CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut r = (i as u32) << 24;
        let mut b = 0u8;
        while b < 8 {
            if (r & 0x8000_0000) != 0 {
                r = (r << 1) ^ 0x04c1_1db7;
            } else {
                r <<= 1;
            }
            b += 1;
        }
        table[i] = r;
        i += 1;
    }
    table
};

fn ogg_crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        let idx = (((crc >> 24) as u8) ^ b) as usize;
        crc = (crc << 8) ^ OGG_CRC32_TABLE[idx];
    }
    crc
}

#[derive(Debug)]
struct OggPacketReader<R> {
    reader: R,
    pending_magic: Option<[u8; 4]>,
    packets: std::collections::VecDeque<Vec<u8>>,
    current_packet: Vec<u8>,
    eos: bool,
}

impl<R: Read> OggPacketReader<R> {
    fn new(reader: R, first_four: [u8; 4]) -> Self {
        Self {
            reader,
            pending_magic: Some(first_four),
            packets: std::collections::VecDeque::new(),
            current_packet: Vec::new(),
            eos: false,
        }
    }

    fn next_packet(&mut self) -> Result<Option<Vec<u8>>, DspUtilError> {
        loop {
            if let Some(pkt) = self.packets.pop_front() {
                return Ok(Some(pkt));
            }
            if self.eos {
                return Ok(None);
            }
            if !self.read_page()? {
                return Ok(None);
            }
        }
    }

    fn read_page(&mut self) -> Result<bool, DspUtilError> {
        let mut hdr = [0u8; 27];
        if let Some(m) = self.pending_magic.take() {
            hdr[0..4].copy_from_slice(&m);
            read_exact_checked(&mut self.reader, &mut hdr[4..27])?;
        } else {
            let mut got = 0usize;
            while got < 27 {
                match self.reader.read(&mut hdr[got..]) {
                    Ok(0) => {
                        if got == 0 {
                            self.eos = true;
                            return Ok(false);
                        }
                        return Err(DspUtilError::MalformedHeader);
                    }
                    Ok(n) => got += n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(DspUtilError::Io(e)),
                }
            }
        }

        if &hdr[0..4] != b"OggS" || hdr[4] != 0 {
            return Err(DspUtilError::MalformedHeader);
        }
        let header_type = hdr[5];
        let expected_crc = u32::from_le_bytes([hdr[22], hdr[23], hdr[24], hdr[25]]);
        let page_segments = usize::from(hdr[26]);

        let mut lacing = vec![0u8; page_segments];
        read_exact_checked(&mut self.reader, &mut lacing)?;

        let body_len: usize = lacing.iter().map(|&l| usize::from(l)).sum();
        let mut body = vec![0u8; body_len];
        read_exact_checked(&mut self.reader, &mut body)?;

        // Verify RFC 3533 Ogg page CRC32
        let mut hdr_for_crc = hdr;
        hdr_for_crc[22] = 0;
        hdr_for_crc[23] = 0;
        hdr_for_crc[24] = 0;
        hdr_for_crc[25] = 0;
        let mut crc = ogg_crc32_update(0, &hdr_for_crc);
        crc = ogg_crc32_update(crc, &lacing);
        crc = ogg_crc32_update(crc, &body);
        if crc != expected_crc {
            return Err(DspUtilError::MalformedHeader);
        }

        // Reassemble packets from lacing segments
        let mut body_pos = 0usize;
        for &seg_len_u8 in &lacing {
            let seg_len = usize::from(seg_len_u8);
            if self.current_packet.len() + seg_len > MAX_OGG_PACKET_BYTES {
                return Err(DspUtilError::MalformedHeader);
            }
            self.current_packet
                .extend_from_slice(&body[body_pos..body_pos + seg_len]);
            body_pos += seg_len;
            if seg_len < 255 {
                let completed = std::mem::take(&mut self.current_packet);
                self.packets.push_back(completed);
            }
        }

        if (header_type & 0x04) != 0 {
            self.eos = true;
        }
        Ok(true)
    }
}

// ---------------------------------------------------------------------------
// Pure-Rust RFC 1321 MD5 Hasher (for optional STREAMINFO MD5 verification)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Md5Hasher {
    state: [u32; 4],
    count_bytes: u64,
    buf: [u8; 64],
    buf_len: usize,
}

impl Md5Hasher {
    fn new() -> Self {
        Self {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            count_bytes: 0,
            buf: [0u8; 64],
            buf_len: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.count_bytes += data.len() as u64;
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finalize(mut self) -> [u8; 16] {
        let total_bits = self.count_bytes.wrapping_mul(8);
        self.update(&[0x80]);
        let pad_zeros = if self.buf_len <= 56 {
            56 - self.buf_len
        } else {
            120 - self.buf_len
        };
        let zeros = [0u8; 64];
        if pad_zeros <= 64 {
            self.update(&zeros[..pad_zeros]);
        } else {
            self.update(&zeros);
            self.update(&zeros[..pad_zeros - 64]);
        }
        self.update(&total_bits.to_le_bytes());

        let mut out = [0u8; 16];
        for (i, &w) in self.state.iter().enumerate() {
            out[i * 4..(i + 1) * 4].copy_from_slice(&w.to_le_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        const S: [u32; 64] = [
            7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20,
            5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
            6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
        ];
        const K: [u32; 64] = [
            0xd76a_a478, 0xe8c7_b756, 0x2420_70db, 0xc1bd_ceee, 0xf57c_0faf, 0x4787_c62a,
            0xa830_4613, 0xfd46_9501, 0x6980_98d8, 0x8b44_f7af, 0xffff_5bb1, 0x895c_d7be,
            0x6b90_1122, 0xfd98_7193, 0xa679_438e, 0x49b4_0821, 0xf61e_2562, 0xc040_b340,
            0x265e_5a51, 0xe9b6_c7aa, 0xd62f_105d, 0x0244_1453, 0xd8a1_e681, 0xe7d3_fbc8,
            0x21e1_cde6, 0xc337_07d6, 0xf4d5_0d87, 0x455a_14ed, 0xa9e3_e905, 0xfcef_a3f8,
            0x676f_02d9, 0x8d2a_4c8a, 0xfffa_3942, 0x8771_f681, 0x6d9d_6122, 0xfde5_380c,
            0xa4be_ea44, 0x4bde_cfa9, 0xf6bb_4b60, 0xbebf_bc70, 0x289b_7ec6, 0xeaa1_27fa,
            0xd4ef_3085, 0x0488_1d05, 0xd9d4_d039, 0xe6db_99e5, 0x1fa2_7cf8, 0xc4ac_5665,
            0xf429_2244, 0x432a_ff97, 0xab94_23a7, 0xfc93_a039, 0x655b_59c3, 0x8f0c_cc92,
            0xffef_f47d, 0x8584_5dd1, 0x6fa8_7e4f, 0xfe2c_e6e0, 0xa301_4314, 0x4e08_11a1,
            0xf753_7e82, 0xbd3a_f235, 0x2ad7_d2bb, 0xeb86_d391,
        ];

        let mut m = [0u32; 16];
        for (slot, &chunk) in m.iter_mut().zip(block.as_chunks::<4>().0.iter()) {
            *slot = u32::from_le_bytes(chunk);
        }

        let [mut a, mut b, mut c, mut d] = self.state;
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(S[i]));
            a = temp;
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
    }
}
