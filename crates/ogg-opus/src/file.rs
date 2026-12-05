//! Pure-Rust Ogg Opus demuxer & decoder (`libopusfile` equivalent) supporting seekable and
//! unseekable readers (safe `seek_fn` dispatch), chained & multiplexed streams,
//! 80 ms pre-roll bisection seeking via verified [`crate::seek`] primitives, RFC 7845 / RFC 8486
//! gain & soft-clipping, surround & Ambisonics stereo downmix, PLC, and `OP_HOLE` recovery.

use std::io::{Read, Seek, SeekFrom};

use ogg_core::{OggError, OggPacket, OggPage, OggStreamState, OggSyncState, MAX_PAGE_SIZE};
use opus_rs::c_style_api::opus_multistream::{
    opus_multistream_decode_float, opus_multistream_decoder_create, opus_multistream_decoder_ctl,
    OpusMultistreamDecoder, OpusMultistreamDecoderCtlRequest, OpusMultistreamDecoderError,
};
use opus_rs::c_style_api::projection::{
    opus_projection_decode_float, opus_projection_decoder_create, opus_projection_decoder_ctl,
    OpusProjectionDecoder, OpusProjectionDecoderCtlRequest, OpusProjectionDecoderError,
};
use opus_rs::{opus_packet_get_nb_samples, opus_pcm_soft_clip, OpusError};

use crate::downmix::downmix_to_stereo;
use crate::granule::{compute_pcm_start, compute_pcm_window, OPUS_SAMPLE_RATE};
use crate::head::{ChannelMapping, OpusHead, OPUS_HEAD_MAGIC};
use crate::seek::{bisect_midpoint, find_link_for_pcm_offset, BisectState, LinkSpan};
use crate::tags::OpusTags;
use crate::{GainType, OggOpusError};

const READ_CHUNK_SIZE: usize = 8192;
const BACKWARD_SCAN_CHUNK: u64 = 65_536;
const MAX_FRAME_SAMPLES: usize = 5760;

fn map_ms_dec_err(err: OpusMultistreamDecoderError) -> OggOpusError {
    OggOpusError::Opus(OpusError::from_code(err.code()).unwrap_or(OpusError::InternalError))
}

fn map_proj_dec_err(err: OpusProjectionDecoderError) -> OggOpusError {
    match err {
        OpusProjectionDecoderError::BadArgument => OggOpusError::Opus(OpusError::BadArg),
        OpusProjectionDecoderError::Multistream(e) => map_ms_dec_err(e),
    }
}

enum LinkDecoder {
    Multistream(OpusMultistreamDecoder<'static>),
    Projection(OpusProjectionDecoder<'static>),
}

impl LinkDecoder {
    fn create(head: &OpusHead) -> Result<Self, OggOpusError> {
        let ch = usize::from(head.channels);
        match &head.mapping {
            ChannelMapping::Family0 => {
                let mapping: &[u8] = if ch == 1 { &[0] } else { &[0, 1] };
                let dec = opus_multistream_decoder_create(
                    OPUS_SAMPLE_RATE as i32,
                    ch,
                    1,
                    ch.saturating_sub(1),
                    mapping,
                )
                .map_err(map_ms_dec_err)?;
                Ok(Self::Multistream(dec))
            }
            ChannelMapping::Family1 {
                stream_count,
                coupled_count,
                mapping,
            }
            | ChannelMapping::Family2 {
                stream_count,
                coupled_count,
                mapping,
            } => {
                let dec = opus_multistream_decoder_create(
                    OPUS_SAMPLE_RATE as i32,
                    ch,
                    usize::from(*stream_count),
                    usize::from(*coupled_count),
                    mapping,
                )
                .map_err(map_ms_dec_err)?;
                Ok(Self::Multistream(dec))
            }
            ChannelMapping::Family3 {
                stream_count,
                coupled_count,
                demixing_matrix,
            } => {
                let mut mat_bytes = Vec::with_capacity(demixing_matrix.len() * 2);
                for &cell in demixing_matrix {
                    mat_bytes.extend_from_slice(&cell.to_le_bytes());
                }
                let dec = opus_projection_decoder_create(
                    OPUS_SAMPLE_RATE as i32,
                    ch,
                    usize::from(*stream_count),
                    usize::from(*coupled_count),
                    &mat_bytes,
                )
                .map_err(map_proj_dec_err)?;
                Ok(Self::Projection(dec))
            }
            ChannelMapping::Family255 { .. } => Err(OggOpusError::Unimplemented),
        }
    }

    fn decode_float(
        &mut self,
        pkt: &[u8],
        pcm: &mut [f32],
        frame_size: usize,
    ) -> Result<usize, OggOpusError> {
        match self {
            Self::Multistream(dec) => {
                opus_multistream_decode_float(dec, pkt, pkt.len(), pcm, frame_size, false)
                    .map_err(map_ms_dec_err)
            }
            Self::Projection(dec) => {
                opus_projection_decode_float(dec, pkt, pkt.len(), pcm, frame_size, false)
                    .map_err(map_proj_dec_err)
            }
        }
    }

    fn decode_plc_float(
        &mut self,
        pcm: &mut [f32],
        frame_size: usize,
    ) -> Result<usize, OggOpusError> {
        match self {
            Self::Multistream(dec) => {
                opus_multistream_decode_float(dec, &[], 0, pcm, frame_size, false)
                    .map_err(map_ms_dec_err)
            }
            Self::Projection(dec) => {
                opus_projection_decode_float(dec, &[], 0, pcm, frame_size, false)
                    .map_err(map_proj_dec_err)
            }
        }
    }

    fn set_gain(&mut self, gain_q8: i32) -> Result<(), OggOpusError> {
        let clamped = gain_q8.clamp(i32::from(i16::MIN), i32::from(i16::MAX));
        match self {
            Self::Multistream(dec) => {
                opus_multistream_decoder_ctl(dec, OpusMultistreamDecoderCtlRequest::SetGain(clamped))
                    .map_err(map_ms_dec_err)
            }
            Self::Projection(dec) => opus_projection_decoder_ctl(
                dec,
                OpusProjectionDecoderCtlRequest::Multistream(
                    OpusMultistreamDecoderCtlRequest::SetGain(clamped),
                ),
            )
            .map_err(map_proj_dec_err),
        }
    }

    fn reset_state(&mut self) -> Result<(), OggOpusError> {
        match self {
            Self::Multistream(dec) => {
                opus_multistream_decoder_ctl(dec, OpusMultistreamDecoderCtlRequest::ResetState)
                    .map_err(map_ms_dec_err)
            }
            Self::Projection(dec) => opus_projection_decoder_ctl(
                dec,
                OpusProjectionDecoderCtlRequest::Multistream(
                    OpusMultistreamDecoderCtlRequest::ResetState,
                ),
            )
            .map_err(map_proj_dec_err),
        }
    }

    fn final_range(&mut self) -> Result<u32, OggOpusError> {
        let mut rng = 0u32;
        match self {
            Self::Multistream(dec) => opus_multistream_decoder_ctl(
                dec,
                OpusMultistreamDecoderCtlRequest::GetFinalRange(&mut rng),
            )
            .map_err(map_ms_dec_err)?,
            Self::Projection(dec) => opus_projection_decoder_ctl(
                dec,
                OpusProjectionDecoderCtlRequest::Multistream(
                    OpusMultistreamDecoderCtlRequest::GetFinalRange(&mut rng),
                ),
            )
            .map_err(map_proj_dec_err)?,
        }
        Ok(rng)
    }
}

#[derive(Debug, Clone)]
struct OggLink {
    serial_no: u32,
    head: OpusHead,
    tags: OpusTags,
    begin_offset: u64,
    data_offset: u64,
    end_offset: u64,
    pcm_start: i64,
    pcm_duration: i64,
    pcm_offset_start: i64,
    has_audio: bool,
}

struct ParsedLinkHeaders {
    serial_no: u32,
    head: OpusHead,
    tags: OpusTags,
    begin_offset: u64,
    data_offset: u64,
    tags_was_eos: bool,
}

/// Pure-Rust Ogg Opus reader & decoder supporting seekable and unseekable streams without
/// requiring a `Seek` bound on `R`.
pub struct OggOpusFile<R> {
    reader: R,
    seek_fn: Option<fn(&mut R, SeekFrom) -> std::io::Result<u64>>,
    reader_pos: u64,
    file_len: Option<u64>,

    sync: OggSyncState,
    stream: OggStreamState,
    eof_reader: bool,
    pending_page: Option<(OggPage, u64, u64)>,

    links: Vec<OggLink>,
    current_link: usize,
    decoder: LinkDecoder,

    link_started: bool,
    link_eos: bool,
    eof: bool,
    cur_gp: i64,
    remaining_pre_skip: u64,
    pcm_pos: u64,

    pcm_buf: Vec<f32>,
    pcm_buf_pos: usize,
    pcm_buf_frames: usize,
    decode_scratch: Vec<f32>,

    gain_type: GainType,
    gain_offset_q8: i32,
    soft_clip_enabled: bool,
    softclip_mem: Vec<f32>,
    stereo_softclip_mem: [f32; 2],
    packet_loss_perc: u8,
    plc_rng: u64,
    record_packet_ranges: bool,
    packet_ranges: Vec<(usize, u32)>,
    last_final_range: u32,
    holes_seen: u64,
}

impl<R: Read + Seek> OggOpusFile<R> {
    /// Opens an Ogg Opus stream from a seekable reader, indexing all chained links.
    ///
    /// If the underlying reader reports that it is not seekable at runtime (e.g., a pipe),
    /// cleanly falls back to unseekable sequential mode.
    pub fn open_reader(mut reader: R) -> Result<Self, OggOpusError> {
        let start_pos = match reader.stream_position() {
            Ok(pos) => pos,
            Err(_) => return Self::open_unseekable(reader),
        };
        let end_pos = match reader.seek(SeekFrom::End(0)) {
            Ok(end) => end,
            Err(_) => return Self::open_unseekable(reader),
        };
        if reader.seek(SeekFrom::Start(start_pos)).is_err() {
            return Self::open_unseekable(reader);
        }

        Self::open_seekable_inner(reader, start_pos, end_pos, <R as Seek>::seek)
    }

    /// Compatibility alias for [`Self::open_reader`].
    pub fn open(reader: R) -> Result<Self, OggOpusError> {
        Self::open_reader(reader)
    }
}

impl<R: Read> OggOpusFile<R> {
    /// Opens an Ogg Opus stream sequentially from any `R: Read` without requiring `Seek`.
    pub fn open_unseekable(mut reader: R) -> Result<Self, OggOpusError> {
        let mut sync = OggSyncState::new();
        let mut reader_pos = 0u64;
        let mut eof_reader = false;
        let mut holes = 0u64;
        let mut pending_page = None;

        let hdrs = read_link_headers(
            &mut reader,
            &mut sync,
            &mut reader_pos,
            &mut eof_reader,
            &mut holes,
            &mut pending_page,
            true,
        )?;
        let Some(hdrs) = hdrs else {
            return Err(OggOpusError::NotFormat);
        };

        let mut decoder = LinkDecoder::create(&hdrs.head)?;
        let ch = usize::from(hdrs.head.channels);
        let gain_q8 = compute_link_gain_q8(&hdrs.head, &hdrs.tags, GainType::Header, 0);
        decoder.set_gain(gain_q8)?;

        let serial = hdrs.serial_no;
        let pre_skip = u64::from(hdrs.head.pre_skip);
        let has_audio = !hdrs.tags_was_eos;
        let link = OggLink {
            serial_no: serial,
            head: hdrs.head,
            tags: hdrs.tags,
            begin_offset: hdrs.begin_offset,
            data_offset: hdrs.data_offset,
            end_offset: hdrs.data_offset,
            pcm_start: 0,
            pcm_duration: 0,
            pcm_offset_start: 0,
            has_audio,
        };

        Ok(Self {
            reader,
            seek_fn: None,
            reader_pos,
            file_len: None,
            sync,
            stream: OggStreamState::new(serial),
            eof_reader,
            pending_page,
            links: vec![link],
            current_link: 0,
            decoder,
            link_started: false,
            link_eos: !has_audio,
            eof: false,
            cur_gp: 0,
            remaining_pre_skip: pre_skip,
            pcm_pos: 0,
            pcm_buf: Vec::new(),
            pcm_buf_pos: 0,
            pcm_buf_frames: 0,
            decode_scratch: vec![0.0f32; MAX_FRAME_SAMPLES * ch],
            gain_type: GainType::Header,
            gain_offset_q8: 0,
            soft_clip_enabled: true,
            softclip_mem: vec![0.0f32; ch],
            stereo_softclip_mem: [0.0f32; 2],
            packet_loss_perc: 0,
            plc_rng: 0x9E37_79B9_7F4A_7C15,
            record_packet_ranges: false,
            packet_ranges: Vec::new(),
            last_final_range: 0,
            holes_seen: holes,
        })
    }

    fn open_seekable_inner(
        mut reader: R,
        start_pos: u64,
        file_len: u64,
        seek_fn: fn(&mut R, SeekFrom) -> std::io::Result<u64>,
    ) -> Result<Self, OggOpusError> {
        let mut links = Vec::new();
        let mut seen_serials = Vec::new();
        let mut next_link_offset = start_pos;
        let mut cum_pcm = 0i64;
        let mut holes = 0u64;

        loop {
            let mut sync = OggSyncState::new();
            let mut reader_pos = seek_fn(&mut reader, SeekFrom::Start(next_link_offset))?;
            let mut eof_reader = false;
            let mut pending_page = None;

            let hdrs = read_link_headers(
                &mut reader,
                &mut sync,
                &mut reader_pos,
                &mut eof_reader,
                &mut holes,
                &mut pending_page,
                links.is_empty(),
            )?;
            let Some(hdrs) = hdrs else {
                if links.is_empty() {
                    return Err(OggOpusError::NotFormat);
                }
                break;
            };

            // Validate decoder creation early (rejects Family 255 with Unimplemented!).
            if hdrs.head.mapping_family == 255 {
                return Err(OggOpusError::Unimplemented);
            }

            let serial_k = hdrs.serial_no;
            if !seen_serials.contains(&serial_k) {
                seen_serials.push(serial_k);
            }

            if hdrs.tags_was_eos {
                let end_offset = hdrs.data_offset;
                links.push(OggLink {
                    serial_no: serial_k,
                    head: hdrs.head,
                    tags: hdrs.tags,
                    begin_offset: hdrs.begin_offset,
                    data_offset: hdrs.data_offset,
                    end_offset,
                    pcm_start: 0,
                    pcm_duration: 0,
                    pcm_offset_start: cum_pcm,
                    has_audio: false,
                });

                if end_offset < file_len {
                    if let Some(next_bos) = find_next_bos_after(
                        &mut reader,
                        seek_fn,
                        end_offset,
                        file_len,
                        &seen_serials,
                    )? {
                        next_link_offset = next_bos;
                        continue;
                    }
                }
                break;
            }

            // Determine `pcm_start` from the first audio page with completed packets.
            let first_audio = probe_first_audio_page(
                &mut reader,
                &mut sync,
                &mut reader_pos,
                &mut eof_reader,
                &mut holes,
                &mut pending_page,
                serial_k,
            )?;

            let Some(first_info) = first_audio else {
                // Header-only stream truncated before any audio packet.
                let end_offset = hdrs.data_offset;
                links.push(OggLink {
                    serial_no: serial_k,
                    head: hdrs.head,
                    tags: hdrs.tags,
                    begin_offset: hdrs.begin_offset,
                    data_offset: hdrs.data_offset,
                    end_offset,
                    pcm_start: 0,
                    pcm_duration: 0,
                    pcm_offset_start: cum_pcm,
                    has_audio: false,
                });
                break;
            };

            let pcm_start = first_info.pcm_start;

            if first_info.is_eos {
                let pcm_end = first_info.granule_position.max(0);
                let pcm_duration = safe_pcm_duration(pcm_start, pcm_end, hdrs.head.pre_skip);
                let end_offset = first_info.page_end;
                links.push(OggLink {
                    serial_no: serial_k,
                    head: hdrs.head,
                    tags: hdrs.tags,
                    begin_offset: hdrs.begin_offset,
                    data_offset: hdrs.data_offset,
                    end_offset,
                    pcm_start,
                    pcm_duration,
                    pcm_offset_start: cum_pcm,
                    has_audio: true,
                });
                cum_pcm = cum_pcm.saturating_add(pcm_duration);

                if end_offset < file_len {
                    if let Some(next_bos) = find_next_bos_after(
                        &mut reader,
                        seek_fn,
                        end_offset,
                        file_len,
                        &seen_serials,
                    )? {
                        next_link_offset = next_bos;
                        continue;
                    }
                }
                break;
            }

            // Probe the end of the file to detect single-link fast path vs chained links.
            let last_page_any = find_last_page_in_range(
                &mut reader,
                seek_fn,
                hdrs.data_offset,
                file_len,
                None,
                false,
            )?;

            let Some((last_page, last_start, last_end)) = last_page_any else {
                let pcm_duration =
                    safe_pcm_duration(pcm_start, first_info.granule_position, hdrs.head.pre_skip);
                links.push(OggLink {
                    serial_no: serial_k,
                    head: hdrs.head,
                    tags: hdrs.tags,
                    begin_offset: hdrs.begin_offset,
                    data_offset: hdrs.data_offset,
                    end_offset: first_info.page_end,
                    pcm_start,
                    pcm_duration,
                    pcm_offset_start: cum_pcm,
                    has_audio: true,
                });
                break;
            };

            if last_page.bitstream_serial_number == serial_k {
                // Single-link or final link fast path.
                let pcm_end = if last_page.granule_position >= 0 {
                    last_page.granule_position
                } else {
                    find_last_page_in_range(
                        &mut reader,
                        seek_fn,
                        hdrs.data_offset,
                        last_start,
                        Some(serial_k),
                        true,
                    )?
                    .map_or(first_info.granule_position, |(p, _, _)| p.granule_position)
                };
                let pcm_duration = safe_pcm_duration(pcm_start, pcm_end, hdrs.head.pre_skip);
                links.push(OggLink {
                    serial_no: serial_k,
                    head: hdrs.head,
                    tags: hdrs.tags,
                    begin_offset: hdrs.begin_offset,
                    data_offset: hdrs.data_offset,
                    end_offset: last_end,
                    pcm_start,
                    pcm_duration,
                    pcm_offset_start: cum_pcm,
                    has_audio: true,
                });
                break;
            }

            // Chained stream: bisect [data_offset, last_start] to locate link k boundary.
            let mut lo = hdrs.data_offset;
            let mut hi = last_start.max(lo);
            while hi.saturating_sub(lo) > BACKWARD_SCAN_CHUNK {
                let mid = bisect_midpoint(lo, hi);
                match find_first_page_in_range(&mut reader, seek_fn, mid, hi)? {
                    None => {
                        hi = mid;
                    }
                    Some((page, page_start, page_end)) => {
                        if seen_serials.contains(&page.bitstream_serial_number) {
                            lo = if page_end > mid && page_end < hi {
                                page_end
                            } else {
                                mid
                            };
                        } else {
                            hi = if page_start < mid && page_start >= lo {
                                page_start
                            } else {
                                mid
                            };
                        }
                    }
                }
            }

            // Linear scan around [lo, min(hi + BACKWARD_SCAN_CHUNK, file_len)] for exact boundary.
            let scan_limit = hi.saturating_add(BACKWARD_SCAN_CHUNK).min(file_len);
            let (mut end_offset, mut pcm_end, mut next_bos_opt) = (
                first_info.page_end,
                first_info.granule_position,
                None::<u64>,
            );

            let mut scan_sync = OggSyncState::new();
            let mut scan_pos = seek_fn(&mut reader, SeekFrom::Start(lo))?;
            let mut scan_eof = false;
            let mut scan_holes = 0u64;
            let mut scan_pending = None;

            while let Some((page, p_start, p_end)) = next_page_from_sync(
                &mut reader,
                &mut scan_sync,
                &mut scan_pos,
                &mut scan_eof,
                &mut scan_holes,
                &mut scan_pending,
            )? {
                if p_start >= scan_limit {
                    break;
                }
                if page.bitstream_serial_number == serial_k {
                    end_offset = p_end;
                    if page.granule_position >= 0 {
                        pcm_end = page.granule_position;
                    }
                } else if !seen_serials.contains(&page.bitstream_serial_number) && page.is_bos() {
                    next_bos_opt = Some(p_start);
                    break;
                }
            }

            // Backward search within `[data_offset, search_end]` guarantees exact end_offset/pcm_end.
            let search_end = next_bos_opt.unwrap_or(scan_limit);
            if let Some((p, _, pe)) = find_last_page_in_range(
                &mut reader,
                seek_fn,
                hdrs.data_offset,
                search_end,
                Some(serial_k),
                false,
            )? {
                end_offset = pe;
                if p.granule_position >= 0 {
                    pcm_end = p.granule_position;
                } else if let Some((gp_page, _, _)) = find_last_page_in_range(
                    &mut reader,
                    seek_fn,
                    hdrs.data_offset,
                    pe,
                    Some(serial_k),
                    true,
                )? {
                    pcm_end = gp_page.granule_position;
                }
            }

            let pcm_duration = safe_pcm_duration(pcm_start, pcm_end, hdrs.head.pre_skip);
            links.push(OggLink {
                serial_no: serial_k,
                head: hdrs.head,
                tags: hdrs.tags,
                begin_offset: hdrs.begin_offset,
                data_offset: hdrs.data_offset,
                end_offset,
                pcm_start,
                pcm_duration,
                pcm_offset_start: cum_pcm,
                has_audio: true,
            });
            cum_pcm = cum_pcm.saturating_add(pcm_duration);

            if let Some(next_bos) = next_bos_opt {
                next_link_offset = next_bos;
                continue;
            }
            if end_offset < file_len {
                if let Some(next_bos) = find_next_bos_after(
                    &mut reader,
                    seek_fn,
                    end_offset,
                    file_len,
                    &seen_serials,
                )? {
                    next_link_offset = next_bos;
                    continue;
                }
            }
            break;
        }

        // Initialize decoder on Link 0 and position reader at Link 0's audio start.
        let link0 = &links[0];
        let mut decoder = LinkDecoder::create(&link0.head)?;
        let ch0 = usize::from(link0.head.channels);
        let gain_q8 = compute_link_gain_q8(&link0.head, &link0.tags, GainType::Header, 0);
        decoder.set_gain(gain_q8)?;

        let reader_pos = seek_fn(&mut reader, SeekFrom::Start(link0.data_offset))?;
        let serial0 = link0.serial_no;
        let pre_skip0 = u64::from(link0.head.pre_skip);
        let pcm_start0 = link0.pcm_start;
        let has_audio0 = link0.has_audio;

        Ok(Self {
            reader,
            seek_fn: Some(seek_fn),
            reader_pos,
            file_len: Some(file_len),
            sync: OggSyncState::new(),
            stream: OggStreamState::new(serial0),
            eof_reader: false,
            pending_page: None,
            links,
            current_link: 0,
            decoder,
            link_started: true,
            link_eos: !has_audio0,
            eof: false,
            cur_gp: pcm_start0,
            remaining_pre_skip: pre_skip0,
            pcm_pos: 0,
            pcm_buf: Vec::new(),
            pcm_buf_pos: 0,
            pcm_buf_frames: 0,
            decode_scratch: vec![0.0f32; MAX_FRAME_SAMPLES * ch0],
            gain_type: GainType::Header,
            gain_offset_q8: 0,
            soft_clip_enabled: true,
            softclip_mem: vec![0.0f32; ch0],
            stereo_softclip_mem: [0.0f32; 2],
            packet_loss_perc: 0,
            plc_rng: 0x9E37_79B9_7F4A_7C15,
            record_packet_ranges: false,
            packet_ranges: Vec::new(),
            last_final_range: 0,
            holes_seen: holes,
        })
    }

    /// Returns `true` if the underlying stream supports seeking.
    #[inline]
    pub fn seekable(&self) -> bool {
        self.seek_fn.is_some()
    }

    /// Returns the number of logical links indexed in a seekable stream, or `1` when unseekable.
    #[inline]
    pub fn link_count(&self) -> usize {
        if self.seekable() {
            self.links.len()
        } else {
            1
        }
    }

    /// Returns the 0-based index of the currently active logical link.
    #[inline]
    pub fn current_link(&self) -> usize {
        self.current_link
    }

    /// Returns the [`OpusHead`] for `link_index` (`None` = active link).
    pub fn head(&self, link_index: Option<usize>) -> Result<&OpusHead, OggOpusError> {
        Ok(&self.resolve_link(link_index)?.head)
    }

    /// Returns the [`OpusTags`] for `link_index` (`None` = active link).
    pub fn tags(&self, link_index: Option<usize>) -> Result<&OpusTags, OggOpusError> {
        Ok(&self.resolve_link(link_index)?.tags)
    }

    /// Returns the bitstream serial number for `link_index` (`None` = active link).
    pub fn serialno(&self, link_index: Option<usize>) -> Result<u32, OggOpusError> {
        Ok(self.resolve_link(link_index)?.serial_no)
    }

    /// Returns the channel count for `link_index` (`None` = active link).
    pub fn channel_count(&self, link_index: Option<usize>) -> Result<u8, OggOpusError> {
        Ok(self.resolve_link(link_index)?.head.channels)
    }

    /// Returns the total 48 kHz PCM duration in per-channel samples for `link_index`
    /// (`None` = entire chained stream). Requires a seekable stream.
    pub fn pcm_total(&self, link_index: Option<usize>) -> Result<u64, OggOpusError> {
        if !self.seekable() {
            return Err(OggOpusError::NotSeekable);
        }
        match link_index {
            None => {
                let mut total = 0u64;
                for link in &self.links {
                    total = total.saturating_add(link.pcm_duration.max(0) as u64);
                }
                Ok(total)
            }
            Some(idx) => {
                let link = self
                    .links
                    .get(idx)
                    .ok_or(OggOpusError::InvalidArgument)?;
                Ok(link.pcm_duration.max(0) as u64)
            }
        }
    }

    /// Returns the current 48 kHz PCM playback position (in per-channel samples).
    #[inline]
    pub fn pcm_tell(&self) -> u64 {
        self.pcm_pos
    }

    /// Returns the current raw byte position in the stream.
    #[inline]
    pub fn raw_tell(&self) -> u64 {
        self.reader_pos
            .saturating_sub(self.sync.buffered_len() as u64)
    }

    /// Returns the total raw byte length for `link_index` (`None` = entire stream).
    /// Requires a seekable stream.
    pub fn raw_total(&self, link_index: Option<usize>) -> Result<u64, OggOpusError> {
        if !self.seekable() {
            return Err(OggOpusError::NotSeekable);
        }
        match link_index {
            None => Ok(self.file_len.unwrap_or(0)),
            Some(idx) => {
                let link = self
                    .links
                    .get(idx)
                    .ok_or(OggOpusError::InvalidArgument)?;
                Ok(link.end_offset.saturating_sub(link.begin_offset))
            }
        }
    }

    /// Configures gain calculation (`Header`, `Album`, `Track`, `Absolute`) plus a Q7.8 dB
    /// offset and immediately applies it to the active decoder.
    pub fn set_gain_offset(
        &mut self,
        gain_type: GainType,
        offset_q8: i32,
    ) -> Result<(), OggOpusError> {
        self.gain_type = gain_type;
        self.gain_offset_q8 = offset_q8;
        self.apply_current_gain()
    }

    /// Enables or disables `opus_pcm_soft_clip` on float output (enabled by default).
    #[inline]
    pub fn set_soft_clip(&mut self, enabled: bool) {
        self.soft_clip_enabled = enabled;
    }

    /// Configures simulated packet loss percentage (`0..=100`) to exercise decoder PLC.
    #[inline]
    pub fn set_packet_loss_perc(&mut self, perc: u8) {
        self.packet_loss_perc = perc.min(100);
    }

    /// Sets the deterministic PRNG seed used for simulated packet loss.
    #[inline]
    pub fn set_packet_loss_seed(&mut self, seed: u64) {
        self.plc_rng = if seed == 0 { 1 } else { seed };
    }

    /// Enables or disables recording of `(packet_len, final_range)` pairs for `--save-range`.
    #[inline]
    pub fn set_record_packet_ranges(&mut self, enabled: bool) {
        self.record_packet_ranges = enabled;
    }

    /// Drains and returns all recorded `(packet_len, final_range)` pairs.
    #[inline]
    pub fn take_packet_ranges(&mut self) -> Vec<(usize, u32)> {
        std::mem::take(&mut self.packet_ranges)
    }

    /// Returns the `OPUS_GET_FINAL_RANGE` value from the most recently decoded packet.
    #[inline]
    pub fn last_final_range(&self) -> u32 {
        self.last_final_range
    }

    /// Returns the cumulative number of Ogg sync/sequence holes (`OP_HOLE`) observed.
    #[inline]
    pub fn holes_seen(&self) -> u64 {
        self.holes_seen
    }

    /// Consumes the decoder and returns the underlying reader `R`.
    #[inline]
    pub fn into_inner(self) -> R {
        self.reader
    }

    /// Seeks to exact 48 kHz PCM position `pcm_offset` across single-link or chained streams
    /// using verified bisection and RFC 7845 §4.6 80 ms (`3,840`-sample) decoder pre-roll.
    pub fn pcm_seek(&mut self, pcm_offset: i64) -> Result<(), OggOpusError> {
        let Some(seek_fn) = self.seek_fn else {
            return Err(OggOpusError::NotSeekable);
        };

        let spans: Vec<LinkSpan> = self
            .links
            .iter()
            .map(|l| LinkSpan {
                pcm_offset_start: l.pcm_offset_start,
                pcm_duration: l.pcm_duration,
                pcm_start: l.pcm_start,
                pre_skip: l.head.pre_skip,
                data_offset: l.data_offset,
                end_offset: l.end_offset,
            })
            .collect();

        let target = find_link_for_pcm_offset(&spans, pcm_offset)?;
        let link = self.links[target.link_index].clone();

        // Exact EOF seek fast path.
        if target.link_index + 1 == self.links.len() && target.local_pcm_offset == link.pcm_duration
        {
            self.activate_link_decoder(target.link_index, true)?;
            self.seek_inner(seek_fn, link.end_offset)?;
            self.stream.reset_with_serial(link.serial_no);
            self.clear_pcm_buffer();
            self.pcm_pos = pcm_offset as u64;
            self.cur_gp = link
                .pcm_start
                .saturating_add(i64::from(link.head.pre_skip))
                .saturating_add(link.pcm_duration);
            self.remaining_pre_skip = 0;
            self.link_started = true;
            self.link_eos = true;
            self.eof = true;
            return Ok(());
        }

        // Switch or reset decoder and apply current gain.
        self.activate_link_decoder(target.link_index, true)?;
        self.clear_pcm_buffer();
        self.eof = false;
        self.link_eos = !link.has_audio;

        // Locate the last audio page whose granule <= target.preroll_gp.
        let mut best_page_offset = link.data_offset;
        let mut best_page_gp = link.pcm_start;
        let mut best_is_data_start = true;

        if target.preroll_gp > link.pcm_start && link.data_offset < link.end_offset {
            let mut bracket = BisectState::new(link.data_offset, link.end_offset)?;
            while !bracket.is_converged() && bracket.span() > 8_192 {
                let mid = bracket.midpoint();
                match find_first_serial_gp_page(
                    &mut self.reader,
                    seek_fn,
                    mid,
                    bracket.hi,
                    link.serial_no,
                )? {
                    Some((po, gp)) => {
                        if gp <= target.preroll_gp {
                            best_page_offset = po;
                            best_page_gp = gp;
                            best_is_data_start = false;
                        }
                        bracket = bracket.step_with_page_offset(Some(po), gp, target.preroll_gp);
                    }
                    None => {
                        bracket = bracket.step_with_page_offset(None, 0, target.preroll_gp);
                    }
                }
            }

            // Linear refinement inside [bracket.lo, bracket.hi).
            let mut scan_sync = OggSyncState::new();
            let mut scan_pos = seek_fn(&mut self.reader, SeekFrom::Start(bracket.lo))?;
            let mut scan_eof = false;
            let mut scan_holes = 0u64;
            let mut scan_pending = None;
            while let Some((page, p_start, _)) = next_page_from_sync(
                &mut self.reader,
                &mut scan_sync,
                &mut scan_pos,
                &mut scan_eof,
                &mut scan_holes,
                &mut scan_pending,
            )? {
                if p_start >= bracket.hi {
                    break;
                }
                if page.bitstream_serial_number != link.serial_no || page.granule_position < 0 {
                    continue;
                }
                if page.granule_position <= target.preroll_gp {
                    best_page_offset = p_start;
                    best_page_gp = page.granule_position;
                    best_is_data_start = false;
                } else {
                    break;
                }
            }
        }

        // Seek to `best_page_offset` and reset sync & stream state.
        self.seek_inner(seek_fn, best_page_offset)?;
        self.stream.reset_with_serial(link.serial_no);
        let ch = usize::from(link.head.channels);

        if !best_is_data_start {
            // Ingest anchor page P (keeping any unfinished packet spanning P -> P+1) and
            // warm-decode its completed packets while discarding their PCM.
            while let Some((page, p_start, _)) = self.next_page()? {
                if page.bitstream_serial_number != link.serial_no {
                    continue;
                }
                if p_start < best_page_offset {
                    continue;
                }
                let _ = self.stream.page_in_with_diagnostics(&page)?;
                let pkts = self.drain_stream_packets();
                for pkt in &pkts {
                    let _ = self.decode_packet_raw(&pkt.data, true)?;
                }
                self.cur_gp = best_page_gp;
                if page.is_eos() {
                    self.link_eos = true;
                }
                break;
            }
        } else {
            self.cur_gp = link.pcm_start;
        }

        // Decode and discard pre-roll until `target.target_gp` is reached.
        let mut page_pcm = Vec::new();
        while !self.link_eos {
            let Some((page, p_start, _)) = self.next_page()? else {
                self.link_eos = true;
                break;
            };
            if p_start >= link.end_offset {
                self.link_eos = true;
                break;
            }
            if page.bitstream_serial_number != link.serial_no {
                continue;
            }

            let _ = self.stream.page_in_with_diagnostics(&page)?;
            let pkts = self.drain_stream_packets();
            if pkts.is_empty() {
                if page.is_eos() {
                    self.link_eos = true;
                }
                continue;
            }

            page_pcm.clear();
            let mut decoded_samples = 0usize;
            for pkt in &pkts {
                let n = self.decode_packet_raw(&pkt.data, true)?;
                page_pcm.extend_from_slice(&self.decode_scratch[..n * ch]);
                decoded_samples += n;
            }

            let valid_samples = if page.is_eos() && page.granule_position >= 0 {
                let expected_end = i128::from(self.cur_gp) + (decoded_samples as i128);
                let trim = if i128::from(page.granule_position) < expected_end {
                    (expected_end - i128::from(page.granule_position))
                        .min(decoded_samples as i128) as usize
                } else {
                    0
                };
                decoded_samples.saturating_sub(trim)
            } else {
                decoded_samples
            };

            let page_start_gp = self.cur_gp;
            let page_valid_end_gp = i128::from(page_start_gp) + (valid_samples as i128);
            self.cur_gp = if page.is_eos() && page.granule_position >= 0 {
                page.granule_position
            } else {
                (i128::from(page_start_gp) + (decoded_samples as i128))
                    .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
            };
            if page.is_eos() {
                self.link_eos = true;
            }

            if page_valid_end_gp <= i128::from(target.target_gp) {
                continue;
            }

            let skip_frames = (i128::from(target.target_gp) - i128::from(page_start_gp))
                .clamp(0, valid_samples as i128) as usize;
            let keep_frames = valid_samples.saturating_sub(skip_frames);
            if keep_frames > 0 {
                self.pcm_buf.clear();
                self.pcm_buf
                    .extend_from_slice(&page_pcm[skip_frames * ch..valid_samples * ch]);
                self.pcm_buf_pos = 0;
                self.pcm_buf_frames = keep_frames;
            }
            break;
        }

        // Reset soft-clip memory right before first post-seek output so pre-roll never bleeds.
        self.softclip_mem.fill(0.0);
        self.stereo_softclip_mem = [0.0; 2];
        self.remaining_pre_skip = 0;
        self.link_started = true;
        self.pcm_pos = pcm_offset as u64;
        Ok(())
    }

    /// Seeks to raw byte offset `byte_offset` in a seekable stream and synchronizes to the
    /// next Ogg page of the containing link.
    pub fn raw_seek(&mut self, byte_offset: u64) -> Result<(), OggOpusError> {
        let Some(seek_fn) = self.seek_fn else {
            return Err(OggOpusError::NotSeekable);
        };
        let file_len = self.file_len.unwrap_or(0);
        if byte_offset > file_len {
            return Err(OggOpusError::InvalidArgument);
        }

        // Locate link containing `byte_offset`.
        let mut link_idx = self.links.len() - 1;
        for (i, l) in self.links.iter().enumerate() {
            if byte_offset < l.end_offset {
                link_idx = i;
                break;
            }
        }
        let link = self.links[link_idx].clone();
        self.activate_link_decoder(link_idx, true)?;
        self.clear_pcm_buffer();

        if byte_offset >= link.end_offset {
            self.seek_inner(seek_fn, link.end_offset)?;
            self.stream.reset_with_serial(link.serial_no);
            self.pcm_pos = link.pcm_offset_start.saturating_add(link.pcm_duration).max(0) as u64;
            self.remaining_pre_skip = 0;
            self.link_started = true;
            self.link_eos = true;
            self.eof = link_idx + 1 == self.links.len();
            return Ok(());
        }

        let target_byte = byte_offset.max(link.data_offset);
        self.seek_inner(seek_fn, target_byte)?;
        self.stream.reset_with_serial(link.serial_no);
        self.eof = false;
        self.link_eos = !link.has_audio;

        if target_byte == link.data_offset {
            self.cur_gp = link.pcm_start;
            self.remaining_pre_skip = u64::from(link.head.pre_skip);
            self.link_started = true;
            self.pcm_pos = link.pcm_offset_start.max(0) as u64;
            return Ok(());
        }

        // Synchronize to the next page of `link.serial_no` with a valid granule position.
        while let Some((page, p_start, _)) = self.next_page()? {
            if p_start >= link.end_offset {
                self.link_eos = true;
                break;
            }
            if page.bitstream_serial_number != link.serial_no {
                continue;
            }
            let _ = self.stream.page_in_with_diagnostics(&page)?;
            let pkts = self.drain_stream_packets();
            for pkt in &pkts {
                let _ = self.decode_packet_raw(&pkt.data, true)?;
            }
            if page.granule_position >= 0 {
                self.cur_gp = page.granule_position;
                let pcm_delta = i128::from(self.cur_gp)
                    - i128::from(link.pcm_start)
                    - i128::from(link.head.pre_skip);
                let local_pcm = pcm_delta.clamp(0, i128::from(link.pcm_duration)) as i64;
                self.pcm_pos = link.pcm_offset_start.saturating_add(local_pcm).max(0) as u64;
                self.remaining_pre_skip = if pcm_delta < 0 {
                    (-pcm_delta).min(i128::from(link.head.pre_skip)) as u64
                } else {
                    0
                };
                self.link_started = true;
                if page.is_eos() {
                    self.link_eos = true;
                }
                self.softclip_mem.fill(0.0);
                self.stereo_softclip_mem = [0.0; 2];
                return Ok(());
            }
            if page.is_eos() {
                self.link_eos = true;
                break;
            }
        }

        self.pcm_pos = link.pcm_offset_start.saturating_add(link.pcm_duration).max(0) as u64;
        self.remaining_pre_skip = 0;
        self.link_started = true;
        self.link_eos = true;
        self.eof = link_idx + 1 == self.links.len();
        self.softclip_mem.fill(0.0);
        self.stereo_softclip_mem = [0.0; 2];
        Ok(())
    }

    /// Decodes interleaved `f32` PCM samples for the active link into `pcm`.
    ///
    /// Returns the number of **per-channel frames** written (`0` indicates EOF).
    /// Leftover frames from a page are buffered internally across partial-buffer calls.
    pub fn read_float(&mut self, pcm: &mut [f32]) -> Result<usize, OggOpusError> {
        if pcm.is_empty() {
            return Ok(0);
        }
        if !self.fill_pcm_buf()? {
            return Ok(0);
        }

        let ch = usize::from(self.active_link().head.channels);
        let max_frames = pcm.len() / ch;
        if max_frames == 0 {
            return Ok(0);
        }

        let avail = self.pcm_buf_frames - self.pcm_buf_pos;
        let take = avail.min(max_frames);
        let src_start = self.pcm_buf_pos * ch;
        let src_end = (self.pcm_buf_pos + take) * ch;
        let dst = &mut pcm[..take * ch];
        dst.copy_from_slice(&self.pcm_buf[src_start..src_end]);

        if self.soft_clip_enabled {
            opus_pcm_soft_clip(dst, take, ch, &mut self.softclip_mem);
        }

        self.pcm_buf_pos += take;
        self.pcm_pos = self.pcm_pos.saturating_add(take as u64);
        Ok(take)
    }

    /// Decodes and downmixes (or mono-upmixes) interleaved stereo `f32` PCM samples into `pcm`.
    ///
    /// Returns the number of **per-channel stereo frames** written (`0` indicates EOF).
    pub fn read_float_stereo(&mut self, pcm: &mut [f32]) -> Result<usize, OggOpusError> {
        let max_frames = pcm.len() / 2;
        if max_frames == 0 {
            return Ok(0);
        }
        if !self.fill_pcm_buf()? {
            return Ok(0);
        }

        let (ch, family) = {
            let head = &self.active_link().head;
            (usize::from(head.channels), head.mapping_family)
        };
        let avail = self.pcm_buf_frames - self.pcm_buf_pos;
        let take = avail.min(max_frames);
        let src = &self.pcm_buf[self.pcm_buf_pos * ch..(self.pcm_buf_pos + take) * ch];
        let dst = &mut pcm[..take * 2];

        downmix_to_stereo(src, dst, take, ch, family)?;
        if self.soft_clip_enabled {
            opus_pcm_soft_clip(dst, take, 2, &mut self.stereo_softclip_mem);
        }

        self.pcm_buf_pos += take;
        self.pcm_pos = self.pcm_pos.saturating_add(take as u64);
        Ok(take)
    }

    fn active_link(&self) -> &OggLink {
        if self.seekable() {
            &self.links[self.current_link]
        } else {
            &self.links[0]
        }
    }

    fn resolve_link(&self, link_index: Option<usize>) -> Result<&OggLink, OggOpusError> {
        match link_index {
            None => Ok(self.active_link()),
            Some(idx) => {
                if self.seekable() {
                    self.links.get(idx).ok_or(OggOpusError::InvalidArgument)
                } else if idx == 0 || idx == self.current_link {
                    Ok(&self.links[0])
                } else {
                    Err(OggOpusError::InvalidArgument)
                }
            }
        }
    }

    fn apply_current_gain(&mut self) -> Result<(), OggOpusError> {
        let gain_q8 = {
            let link = self.active_link();
            compute_link_gain_q8(&link.head, &link.tags, self.gain_type, self.gain_offset_q8)
        };
        self.decoder.set_gain(gain_q8)
    }

    fn activate_link_decoder(
        &mut self,
        link_idx: usize,
        force_reset: bool,
    ) -> Result<(), OggOpusError> {
        let ch = usize::from(self.links[link_idx].head.channels);
        if self.current_link != link_idx {
            self.decoder = LinkDecoder::create(&self.links[link_idx].head)?;
            self.decode_scratch.resize(MAX_FRAME_SAMPLES * ch, 0.0);
            self.softclip_mem = vec![0.0f32; ch];
            self.stereo_softclip_mem = [0.0f32; 2];
            self.current_link = link_idx;
        } else if force_reset {
            self.decoder.reset_state()?;
            self.softclip_mem.fill(0.0);
            self.stereo_softclip_mem = [0.0f32; 2];
        }
        self.apply_current_gain()
    }

    fn clear_pcm_buffer(&mut self) {
        self.pcm_buf.clear();
        self.pcm_buf_pos = 0;
        self.pcm_buf_frames = 0;
    }

    fn seek_inner(
        &mut self,
        seek_fn: fn(&mut R, SeekFrom) -> std::io::Result<u64>,
        pos: u64,
    ) -> Result<(), OggOpusError> {
        self.reader_pos = seek_fn(&mut self.reader, SeekFrom::Start(pos))?;
        self.sync.reset();
        self.eof_reader = false;
        self.pending_page = None;
        Ok(())
    }

    fn next_page(&mut self) -> Result<Option<(OggPage, u64, u64)>, OggOpusError> {
        next_page_from_sync(
            &mut self.reader,
            &mut self.sync,
            &mut self.reader_pos,
            &mut self.eof_reader,
            &mut self.holes_seen,
            &mut self.pending_page,
        )
    }

    fn drain_stream_packets(&mut self) -> Vec<OggPacket> {
        let mut pkts = Vec::new();
        loop {
            match self.stream.packet_out() {
                Ok(Some(pkt)) => pkts.push(pkt),
                Ok(None) => break,
                Err(OggError::Discontinuity) => {
                    self.holes_seen += 1;
                }
                Err(_) => break,
            }
        }
        pkts
    }

    fn decode_packet_raw(&mut self, pkt: &[u8], is_preroll: bool) -> Result<usize, OggOpusError> {
        let pkt_samples = opus_packet_get_nb_samples(pkt, pkt.len(), OPUS_SAMPLE_RATE as u32)
            .map_err(OpusError::from)?;
        let lost = !is_preroll
            && self.packet_loss_perc > 0
            && (xorshift64(&mut self.plc_rng) % 100) < u64::from(self.packet_loss_perc);

        let decoded = if lost {
            self.decoder
                .decode_plc_float(&mut self.decode_scratch, pkt_samples)?
        } else {
            self.decoder
                .decode_float(pkt, &mut self.decode_scratch, MAX_FRAME_SAMPLES)?
        };

        if !is_preroll {
            let rng = self.decoder.final_range()?;
            self.last_final_range = rng;
            if self.record_packet_ranges {
                self.packet_ranges.push((pkt.len(), rng));
            }
        }
        Ok(decoded)
    }

    fn transition_to_next_link(&mut self) -> Result<bool, OggOpusError> {
        if let Some(seek_fn) = self.seek_fn {
            if self.current_link + 1 >= self.links.len() {
                self.eof = true;
                return Ok(false);
            }
            let next_idx = self.current_link + 1;
            let next_link = self.links[next_idx].clone();
            self.activate_link_decoder(next_idx, true)?;
            self.seek_inner(seek_fn, next_link.data_offset)?;
            self.stream.reset_with_serial(next_link.serial_no);
            self.cur_gp = next_link.pcm_start;
            self.remaining_pre_skip = u64::from(next_link.head.pre_skip);
            self.link_started = true;
            self.link_eos = !next_link.has_audio;
            return Ok(true);
        }

        // Unseekable chaining: scan forward in the existing `OggSyncState`.
        let hdrs = read_link_headers(
            &mut self.reader,
            &mut self.sync,
            &mut self.reader_pos,
            &mut self.eof_reader,
            &mut self.holes_seen,
            &mut self.pending_page,
            false,
        )?;
        let Some(hdrs) = hdrs else {
            self.eof = true;
            return Ok(false);
        };

        let decoder = LinkDecoder::create(&hdrs.head)?;
        let ch = usize::from(hdrs.head.channels);
        let serial = hdrs.serial_no;
        let pre_skip = u64::from(hdrs.head.pre_skip);
        let has_audio = !hdrs.tags_was_eos;

        self.links[0] = OggLink {
            serial_no: serial,
            head: hdrs.head,
            tags: hdrs.tags,
            begin_offset: hdrs.begin_offset,
            data_offset: hdrs.data_offset,
            end_offset: hdrs.data_offset,
            pcm_start: 0,
            pcm_duration: 0,
            pcm_offset_start: self.pcm_pos.min(i64::MAX as u64) as i64,
            has_audio,
        };
        self.current_link += 1;
        self.decoder = decoder;
        self.decode_scratch.resize(MAX_FRAME_SAMPLES * ch, 0.0);
        self.softclip_mem = vec![0.0f32; ch];
        self.stereo_softclip_mem = [0.0f32; 2];
        self.apply_current_gain()?;

        self.stream.reset_with_serial(serial);
        self.cur_gp = 0;
        self.remaining_pre_skip = pre_skip;
        self.link_started = false;
        self.link_eos = !has_audio;
        Ok(true)
    }

    fn fill_pcm_buf(&mut self) -> Result<bool, OggOpusError> {
        while self.pcm_buf_pos >= self.pcm_buf_frames {
            if self.eof {
                return Ok(false);
            }
            if self.link_eos {
                if !self.transition_to_next_link()? {
                    return Ok(false);
                }
                continue;
            }

            let cur_serial = self.active_link().serial_no;
            let ch = usize::from(self.active_link().head.channels);
            let link_end_offset = if self.seekable() {
                Some(self.active_link().end_offset)
            } else {
                None
            };

            let Some((page, p_start, p_end)) = self.next_page()? else {
                self.link_eos = true;
                continue;
            };

            if let Some(end_off) = link_end_offset {
                if p_start >= end_off {
                    self.pending_page = Some((page, p_start, p_end));
                    self.link_eos = true;
                    continue;
                }
            }

            if page.bitstream_serial_number != cur_serial {
                if page.is_bos() {
                    // Truncated link followed immediately by next chained link.
                    self.pending_page = Some((page, p_start, p_end));
                    self.link_eos = true;
                }
                continue;
            }

            let diag = self.stream.page_in_with_diagnostics(&page)?;
            let mut saw_hole = diag.sequence_gap.is_some();
            if diag.sequence_gap.is_some() {
                self.holes_seen += 1;
            }

            let mut pkts = Vec::new();
            loop {
                match self.stream.packet_out() {
                    Ok(Some(pkt)) => pkts.push(pkt),
                    Ok(None) => break,
                    Err(OggError::Discontinuity) => {
                        saw_hole = true;
                        if diag.sequence_gap.is_none() {
                            self.holes_seen += 1;
                        }
                    }
                    Err(e) => return Err(OggOpusError::Ogg(e)),
                }
            }

            if pkts.is_empty() {
                if page.is_eos() {
                    self.link_eos = true;
                }
                continue;
            }

            let mut page_samples = 0i64;
            for pkt in &pkts {
                let n = opus_packet_get_nb_samples(&pkt.data, pkt.data.len(), OPUS_SAMPLE_RATE as u32)
                    .map_err(OpusError::from)?;
                page_samples = page_samples.saturating_add(n as i64);
            }

            if !self.link_started {
                let init = compute_pcm_start(page.granule_position, page_samples, page.is_eos())?;
                self.cur_gp = init.pcm_start;
                self.link_started = true;
                if !self.seekable() {
                    self.links[0].pcm_start = init.pcm_start;
                }
            } else if saw_hole && page.granule_position >= 0 {
                self.cur_gp = (i128::from(page.granule_position) - i128::from(page_samples))
                    .clamp(0, i128::from(i64::MAX)) as i64;
            }

            // Cap upfront pre-allocation before packet 0 is validated to prevent OOM
            // amplification from crafted multi-channel pages with bogus TOC headers.
            const MAX_INITIAL_PAGE_PCM_SAMPLES: usize = MAX_FRAME_SAMPLES * 2 * 2;
            let initial_samples = (page_samples.max(0) as usize)
                .saturating_mul(ch)
                .min(MAX_INITIAL_PAGE_PCM_SAMPLES);
            let mut page_pcm = Vec::with_capacity(initial_samples);
            let mut decoded_page_samples = 0usize;
            for pkt in &pkts {
                let n = self.decode_packet_raw(&pkt.data, false)?;
                page_pcm.extend_from_slice(&self.decode_scratch[..n * ch]);
                decoded_page_samples += n;
            }

            let page_end_trim = if page.is_eos() && page.granule_position >= 0 {
                let expected_end = i128::from(self.cur_gp) + (decoded_page_samples as i128);
                if i128::from(page.granule_position) < expected_end {
                    (expected_end - i128::from(page.granule_position))
                        .min(i128::from(u64::MAX)) as u64
                } else {
                    0
                }
            } else {
                0
            };

            let window = compute_pcm_window(
                decoded_page_samples as u64,
                self.remaining_pre_skip,
                page_end_trim,
            );
            self.remaining_pre_skip = window.remaining_pre_skip;
            self.cur_gp = if page.is_eos() && page.granule_position >= 0 {
                page.granule_position
            } else {
                (i128::from(self.cur_gp) + (decoded_page_samples as i128))
                    .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
            };
            if page.is_eos() {
                self.link_eos = true;
            }

            if window.emit_len > 0 {
                let start = (window.emit_start as usize) * ch;
                let end = ((window.emit_start + window.emit_len) as usize) * ch;
                self.pcm_buf.clear();
                self.pcm_buf.extend_from_slice(&page_pcm[start..end]);
                self.pcm_buf_pos = 0;
                self.pcm_buf_frames = window.emit_len as usize;
                return Ok(true);
            }
        }
        Ok(true)
    }
}

fn compute_link_gain_q8(
    head: &OpusHead,
    tags: &OpusTags,
    gain_type: GainType,
    offset_q8: i32,
) -> i32 {
    let base: i64 = match gain_type {
        GainType::Header => i64::from(head.output_gain),
        GainType::Album => {
            i64::from(head.output_gain)
                + i64::from(tags.r128_album_gain().ok().flatten().unwrap_or(0))
        }
        GainType::Track => {
            i64::from(head.output_gain)
                + i64::from(tags.r128_track_gain().ok().flatten().unwrap_or(0))
        }
        GainType::Absolute => 0,
    };
    (base + i64::from(offset_q8)).clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i32
}

fn safe_pcm_duration(pcm_start: i64, pcm_end: i64, pre_skip: u16) -> i64 {
    let raw = i128::from(pcm_end) - i128::from(pcm_start) - i128::from(pre_skip);
    if raw <= 0 {
        0
    } else {
        raw.min(i128::from(i64::MAX)) as i64
    }
}

fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    if x == 0 {
        x = 0x9E37_79B9_7F4A_7C15;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

fn next_page_from_sync<R: Read>(
    reader: &mut R,
    sync: &mut OggSyncState,
    reader_pos: &mut u64,
    eof_reader: &mut bool,
    holes: &mut u64,
    pending_page: &mut Option<(OggPage, u64, u64)>,
) -> Result<Option<(OggPage, u64, u64)>, OggOpusError> {
    if let Some(p) = pending_page.take() {
        return Ok(Some(p));
    }

    let mut chunk = [0u8; READ_CHUNK_SIZE];
    loop {
        let (page_opt, skipped) = if *eof_reader {
            sync.page_out_with_skipped_eof()
        } else {
            sync.page_out_with_skipped()
        };
        if skipped > 0 {
            *holes += 1;
        }
        if let Some(page) = page_opt {
            let page_end = reader_pos.saturating_sub(sync.buffered_len() as u64);
            let page_start = page_end.saturating_sub(page.total_size() as u64);
            return Ok(Some((page, page_start, page_end)));
        }
        if *eof_reader {
            return Ok(None);
        }

        let n = reader.read(&mut chunk)?;
        if n == 0 {
            *eof_reader = true;
        } else {
            *reader_pos = reader_pos.saturating_add(n as u64);
            sync.write(&chunk[..n]);
        }
    }
}

fn read_link_headers<R: Read>(
    reader: &mut R,
    sync: &mut OggSyncState,
    reader_pos: &mut u64,
    eof_reader: &mut bool,
    holes: &mut u64,
    pending_page: &mut Option<(OggPage, u64, u64)>,
    strict_first_page: bool,
) -> Result<Option<ParsedLinkHeaders>, OggOpusError> {
    let mut chosen: Option<(u32, OpusHead, u64, OggStreamState)> = None;
    let mut saw_any_bos = false;

    while let Some((page, p_start, _)) =
        next_page_from_sync(reader, sync, reader_pos, eof_reader, holes, pending_page)?
    {
        if !page.is_bos() {
            if !saw_any_bos {
                if strict_first_page {
                    return Err(OggOpusError::NotFormat);
                }
                continue;
            }
            return Err(OggOpusError::NotFormat);
        }
        saw_any_bos = true;

        let mut tmp_stream = OggStreamState::new(page.bitstream_serial_number);
        tmp_stream.page_in(&page)?;
        let Some(pkt) = tmp_stream.packet_out()? else {
            continue;
        };
        if pkt.data.len() >= OPUS_HEAD_MAGIC.len() && pkt.data[..8] == OPUS_HEAD_MAGIC {
            let head = OpusHead::parse(&pkt.data)?;
            chosen = Some((page.bitstream_serial_number, head, p_start, tmp_stream));
            break;
        }
    }

    let Some((serial_no, head, begin_offset, mut stream)) = chosen else {
        return Ok(None);
    };

    // Read pages belonging to `serial_no` until the 2nd packet (`OpusTags`) completes.
    let mut data_offset = begin_offset;
    let mut tags_pkt: Option<OggPacket> = None;

    while let Some((page, _p_start, p_end)) =
        next_page_from_sync(reader, sync, reader_pos, eof_reader, holes, pending_page)?
    {
        if page.bitstream_serial_number != serial_no {
            continue;
        }
        stream.page_in(&page)?;
        data_offset = p_end;
        if let Some(pkt) = stream.packet_out()? {
            tags_pkt = Some(pkt);
            break;
        }
        if page.is_eos() {
            return Err(OggOpusError::BadHeader);
        }
    }

    let Some(tags_pkt) = tags_pkt else {
        return Err(OggOpusError::BadHeader);
    };

    let parsed = OpusTags::parse_with_diagnostics(&tags_pkt.data)?;
    Ok(Some(ParsedLinkHeaders {
        serial_no,
        head,
        tags: parsed.tags,
        begin_offset,
        data_offset,
        tags_was_eos: tags_pkt.eos,
    }))
}

struct FirstAudioInfo {
    pcm_start: i64,
    granule_position: i64,
    page_end: u64,
    is_eos: bool,
}

fn probe_first_audio_page<R: Read>(
    reader: &mut R,
    sync: &mut OggSyncState,
    reader_pos: &mut u64,
    eof_reader: &mut bool,
    holes: &mut u64,
    pending_page: &mut Option<(OggPage, u64, u64)>,
    serial_no: u32,
) -> Result<Option<FirstAudioInfo>, OggOpusError> {
    let mut stream = OggStreamState::new(serial_no);
    while let Some((page, p_start, p_end)) =
        next_page_from_sync(reader, sync, reader_pos, eof_reader, holes, pending_page)?
    {
        if page.bitstream_serial_number != serial_no {
            if page.is_bos() {
                *pending_page = Some((page, p_start, p_end));
                return Ok(None);
            }
            continue;
        }

        let _ = stream.page_in_with_diagnostics(&page)?;
        let mut pkts = Vec::new();
        loop {
            match stream.packet_out() {
                Ok(Some(p)) => pkts.push(p),
                Ok(None) => break,
                Err(OggError::Discontinuity) => {}
                Err(e) => return Err(OggOpusError::Ogg(e)),
            }
        }

        if pkts.is_empty() {
            if page.is_eos() {
                return Ok(None);
            }
            continue;
        }

        let mut page_samples = 0i64;
        for pkt in &pkts {
            let n = opus_packet_get_nb_samples(&pkt.data, pkt.data.len(), OPUS_SAMPLE_RATE as u32)
                .map_err(OpusError::from)?;
            page_samples = page_samples.saturating_add(n as i64);
        }

        let init = compute_pcm_start(page.granule_position, page_samples, page.is_eos())?;
        return Ok(Some(FirstAudioInfo {
            pcm_start: init.pcm_start,
            granule_position: page.granule_position,
            page_end: p_end,
            is_eos: page.is_eos(),
        }));
    }
    Ok(None)
}

fn find_last_page_in_range<R: Read>(
    reader: &mut R,
    seek_fn: fn(&mut R, SeekFrom) -> std::io::Result<u64>,
    min_offset: u64,
    max_offset: u64,
    serial_filter: Option<u32>,
    require_non_neg_gp: bool,
) -> Result<Option<(OggPage, u64, u64)>, OggOpusError> {
    if max_offset <= min_offset {
        return Ok(None);
    }

    let overlap = MAX_PAGE_SIZE as u64;
    let mut end = max_offset;
    let mut buf = Vec::new();

    loop {
        let start = end.saturating_sub(BACKWARD_SCAN_CHUNK).max(min_offset);
        let window_end = end.saturating_add(overlap).min(max_offset);
        let to_read = (window_end - start) as usize;

        seek_fn(reader, SeekFrom::Start(start))?;
        buf.clear();
        buf.resize(to_read, 0u8);
        let mut filled = 0usize;
        while filled < to_read {
            let n = reader.read(&mut buf[filled..])?;
            if n == 0 {
                break;
            }
            filled += n;
        }

        let mut sync = OggSyncState::new();
        sync.write(&buf[..filled]);
        let window_actual_end = start + filled as u64;
        let mut best: Option<(OggPage, u64, u64)> = None;

        loop {
            let (page_opt, _) = sync.page_out_with_skipped_eof();
            let Some(page) = page_opt else {
                break;
            };
            let page_end = window_actual_end.saturating_sub(sync.buffered_len() as u64);
            let page_start = page_end.saturating_sub(page.total_size() as u64);
            if page_end > max_offset {
                break;
            }
            if let Some(s) = serial_filter {
                if page.bitstream_serial_number != s {
                    continue;
                }
            }
            if require_non_neg_gp && page.granule_position < 0 {
                continue;
            }
            best = Some((page, page_start, page_end));
        }

        if best.is_some() || start <= min_offset {
            return Ok(best);
        }
        end = start;
    }
}

fn find_first_page_in_range<R: Read>(
    reader: &mut R,
    seek_fn: fn(&mut R, SeekFrom) -> std::io::Result<u64>,
    start_offset: u64,
    end_limit: u64,
) -> Result<Option<(OggPage, u64, u64)>, OggOpusError> {
    if start_offset >= end_limit {
        return Ok(None);
    }

    let mut sync = OggSyncState::new();
    let mut pos = seek_fn(reader, SeekFrom::Start(start_offset))?;
    let mut eof = false;
    let mut holes = 0u64;
    let mut pending = None;

    if let Some((page, p_start, p_end)) =
        next_page_from_sync(reader, &mut sync, &mut pos, &mut eof, &mut holes, &mut pending)?
    {
        if p_start >= end_limit {
            return Ok(None);
        }
        return Ok(Some((page, p_start, p_end)));
    }
    Ok(None)
}

fn find_first_serial_gp_page<R: Read>(
    reader: &mut R,
    seek_fn: fn(&mut R, SeekFrom) -> std::io::Result<u64>,
    start_offset: u64,
    end_limit: u64,
    serial_no: u32,
) -> Result<Option<(u64, i64)>, OggOpusError> {
    if start_offset >= end_limit {
        return Ok(None);
    }

    let mut sync = OggSyncState::new();
    let mut pos = seek_fn(reader, SeekFrom::Start(start_offset))?;
    let mut eof = false;
    let mut holes = 0u64;
    let mut pending = None;

    while let Some((page, p_start, _)) =
        next_page_from_sync(reader, &mut sync, &mut pos, &mut eof, &mut holes, &mut pending)?
    {
        if p_start >= end_limit {
            return Ok(None);
        }
        if page.bitstream_serial_number == serial_no && page.granule_position >= 0 {
            return Ok(Some((p_start, page.granule_position)));
        }
    }
    Ok(None)
}

fn find_next_bos_after<R: Read>(
    reader: &mut R,
    seek_fn: fn(&mut R, SeekFrom) -> std::io::Result<u64>,
    start_offset: u64,
    file_len: u64,
    seen_serials: &[u32],
) -> Result<Option<u64>, OggOpusError> {
    if start_offset >= file_len {
        return Ok(None);
    }

    let mut sync = OggSyncState::new();
    let mut pos = seek_fn(reader, SeekFrom::Start(start_offset))?;
    let mut eof = false;
    let mut holes = 0u64;
    let mut pending = None;

    while let Some((page, p_start, _)) =
        next_page_from_sync(reader, &mut sync, &mut pos, &mut eof, &mut holes, &mut pending)?
    {
        if page.is_bos() && !seen_serials.contains(&page.bitstream_serial_number) {
            return Ok(Some(p_start));
        }
    }
    Ok(None)
}
