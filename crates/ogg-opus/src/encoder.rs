//! Pure-Rust Ogg Opus encoder (`libopusenc` equivalent) supporting all 5 RFC 7845 / RFC 8486
//! channel mapping families (`0, 1, 2, 3, 255`), arbitrary input sample rates via
//! [`SincResampler`], deferred header emission, LPC tail extrapolation, gapless stream chaining,
//! pull/callback sinks, packet callbacks, and full container/codec CTL forwarding.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicU32, Ordering};

use ogg_core::{OggPacket, OggPage, OggStreamState};
use opus_rs::c_style_api::opus_encoder::{
    opus_encoder_ctl, OpusEncoderCtlError, OpusEncoderCtlRequest,
};
use opus_rs::c_style_api::opus_multistream::{
    opus_multistream_encode_float, opus_multistream_encoder_create, opus_multistream_encoder_ctl,
    opus_multistream_surround_encoder_create, OpusMultistreamEncoder,
    OpusMultistreamEncoderCtlRequest, OpusMultistreamEncoderError,
};
use opus_rs::c_style_api::projection::{
    opus_projection_ambisonics_encoder_create, opus_projection_encode_float,
    opus_projection_encoder_ctl, OpusProjectionEncoder, OpusProjectionEncoderCtlRequest,
    OpusProjectionEncoderError,
};
use opus_rs::OpusError;

use crate::head::{is_valid_ambisonics_channels, ChannelMapping, OpusHead};
use crate::resampler::SincResampler;
use crate::tags::OpusTags;
use crate::{OggOpusError, OpeCtl};

/// Default `OPUS_AUTO` sentinel (`-1000`).
pub const OPUS_AUTO: i32 = -1000;
/// Default `OPUS_BITRATE_MAX` sentinel (`-1`).
pub const OPUS_BITRATE_MAX: i32 = -1;

/// Opus VoIP application mode (`2048`).
pub const OPUS_APPLICATION_VOIP: i32 = 2048;
/// Opus general audio application mode (`2049`).
pub const OPUS_APPLICATION_AUDIO: i32 = 2049;
/// Opus restricted low-delay application mode (`2051`).
pub const OPUS_APPLICATION_RESTRICTED_LOWDELAY: i32 = 2051;

/// Opus signal hint: voice (`3001`).
pub const OPUS_SIGNAL_VOICE: i32 = 3001;
/// Opus signal hint: music (`3002`).
pub const OPUS_SIGNAL_MUSIC: i32 = 3002;

/// Opus bandwidth: narrowband 4 kHz (`1101`).
pub const OPUS_BANDWIDTH_NARROWBAND: i32 = 1101;
/// Opus bandwidth: mediumband 6 kHz (`1102`).
pub const OPUS_BANDWIDTH_MEDIUMBAND: i32 = 1102;
/// Opus bandwidth: wideband 8 kHz (`1103`).
pub const OPUS_BANDWIDTH_WIDEBAND: i32 = 1103;
/// Opus bandwidth: superwideband 12 kHz (`1104`).
pub const OPUS_BANDWIDTH_SUPERWIDEBAND: i32 = 1104;
/// Opus bandwidth: fullband 20 kHz (`1105`).
pub const OPUS_BANDWIDTH_FULLBAND: i32 = 1105;

/// Opus expert frame duration: caller-selected argument (`5000`).
pub const OPUS_FRAMESIZE_ARG: i32 = 5000;
/// Opus expert frame duration: 2.5 ms (`120` samples @ 48 kHz).
pub const OPUS_FRAMESIZE_2_5_MS: i32 = 5001;
/// Opus expert frame duration: 5 ms (`240` samples @ 48 kHz).
pub const OPUS_FRAMESIZE_5_MS: i32 = 5002;
/// Opus expert frame duration: 10 ms (`480` samples @ 48 kHz).
pub const OPUS_FRAMESIZE_10_MS: i32 = 5003;
/// Opus expert frame duration: 20 ms (`960` samples @ 48 kHz).
pub const OPUS_FRAMESIZE_20_MS: i32 = 5004;
/// Opus expert frame duration: 40 ms (`1920` samples @ 48 kHz).
pub const OPUS_FRAMESIZE_40_MS: i32 = 5005;
/// Opus expert frame duration: 60 ms (`2880` samples @ 48 kHz).
pub const OPUS_FRAMESIZE_60_MS: i32 = 5006;
/// Opus expert frame duration: 80 ms (`3840` samples @ 48 kHz).
pub const OPUS_FRAMESIZE_80_MS: i32 = 5007;
/// Opus expert frame duration: 100 ms (`4800` samples @ 48 kHz).
pub const OPUS_FRAMESIZE_100_MS: i32 = 5008;
/// Opus expert frame duration: 120 ms (`5760` samples @ 48 kHz).
pub const OPUS_FRAMESIZE_120_MS: i32 = 5009;

const OPUS_RATE: u32 = 48_000;
const DEFAULT_FRAME_SIZE: usize = 960;
const DEFAULT_DECISION_DELAY: i32 = 96_000;
const DEFAULT_MAX_OGG_DELAY: i32 = 48_000;
const DEFAULT_COMMENT_PADDING: i32 = 512;
const CHAIN_PREROLL_SAMPLES: u64 = 3_840;
const LPC_HISTORY_SAMPLES: usize = 240;
const LPC_ORDER: usize = 8;

static SERIAL_COUNTER: AtomicU32 = AtomicU32::new(1);

fn next_auto_serial() -> u32 {
    let n = SERIAL_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut x = n.wrapping_mul(0x9E37_79B9).wrapping_add(0x4F1B_BCDC);
    x ^= x >> 16;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    if x == 0 {
        1
    } else {
        x
    }
}

fn map_ms_enc_err(err: OpusMultistreamEncoderError) -> OggOpusError {
    OggOpusError::Opus(OpusError::from_code(err.code()).unwrap_or(OpusError::InternalError))
}

fn map_proj_enc_err(err: OpusProjectionEncoderError) -> OggOpusError {
    match err {
        OpusProjectionEncoderError::BadArgument | OpusProjectionEncoderError::SizeOverflow => {
            OggOpusError::BadArg
        }
        OpusProjectionEncoderError::Unimplemented => OggOpusError::Unimplemented,
        OpusProjectionEncoderError::Multistream(e) => map_ms_enc_err(e),
    }
}

fn map_single_ctl_err(err: OpusEncoderCtlError) -> OggOpusError {
    match err {
        OpusEncoderCtlError::BadArgument => OggOpusError::Opus(OpusError::BadArg),
        OpusEncoderCtlError::Unimplemented => OggOpusError::Opus(OpusError::Unimplemented),
        OpusEncoderCtlError::Silk(_) | OpusEncoderCtlError::InternalError => {
            OggOpusError::Opus(OpusError::InternalError)
        }
    }
}

fn framesize_from_expert_ctl(value: i32) -> Result<usize, OggOpusError> {
    match value {
        OPUS_FRAMESIZE_ARG => Ok(DEFAULT_FRAME_SIZE),
        OPUS_FRAMESIZE_2_5_MS => Ok(120),
        OPUS_FRAMESIZE_5_MS => Ok(240),
        OPUS_FRAMESIZE_10_MS => Ok(480),
        OPUS_FRAMESIZE_20_MS => Ok(960),
        OPUS_FRAMESIZE_40_MS => Ok(1920),
        OPUS_FRAMESIZE_60_MS => Ok(2880),
        OPUS_FRAMESIZE_80_MS => Ok(3840),
        OPUS_FRAMESIZE_100_MS => Ok(4800),
        OPUS_FRAMESIZE_120_MS => Ok(5760),
        _ => Err(OggOpusError::BadArg),
    }
}

/// Sink for pull-mode encoding (`OggOpusEncoder::new_pull`), buffering complete Ogg pages.
#[derive(Debug, Default)]
pub struct PullSink {
    pages: VecDeque<Vec<u8>>,
}

impl PullSink {
    /// Pops the next complete serialized Ogg page, if available.
    pub fn pop_page(&mut self) -> Option<Vec<u8>> {
        self.pages.pop_front()
    }

    /// Consumes the sink and returns all remaining queued Ogg pages.
    pub fn into_pages(self) -> VecDeque<Vec<u8>> {
        self.pages
    }

    /// Returns the number of queued Ogg pages waiting to be pulled.
    pub fn pending_count(&self) -> usize {
        self.pages.len()
    }
}

impl Write for PullSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if !buf.is_empty() {
            self.pages.push_back(buf.to_vec());
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Sink for callback-mode encoding (`OggOpusEncoder::new_callbacks`).
pub struct CallbackSink<WF, CF> {
    write_fn: WF,
    close_fn: Option<CF>,
    closed: bool,
}

impl<WF, CF> CallbackSink<WF, CF>
where
    WF: FnMut(&[u8]) -> std::io::Result<()>,
    CF: FnOnce() -> std::io::Result<()>,
{
    /// Creates a new callback sink from write and close closures.
    pub fn new(write_fn: WF, close_fn: CF) -> Self {
        Self {
            write_fn,
            close_fn: Some(close_fn),
            closed: false,
        }
    }

    /// Invokes the close callback once (idempotent on repeated calls).
    pub fn close(&mut self) -> std::io::Result<()> {
        if !self.closed {
            self.closed = true;
            if let Some(close_fn) = self.close_fn.take() {
                close_fn()?;
            }
        }
        Ok(())
    }
}

impl<WF, CF> Write for CallbackSink<WF, CF>
where
    WF: FnMut(&[u8]) -> std::io::Result<()>,
{
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if !buf.is_empty() {
            (self.write_fn)(buf)?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

enum InnerOpusEncoder {
    Multistream(OpusMultistreamEncoder<'static>),
    Projection(OpusProjectionEncoder<'static>),
}

impl InnerOpusEncoder {
    fn encode_float(
        &mut self,
        pcm: &[f32],
        frame_size: usize,
        out: &mut [u8],
    ) -> Result<usize, OggOpusError> {
        match self {
            Self::Multistream(enc) => {
                opus_multistream_encode_float(enc, pcm, frame_size, out).map_err(map_ms_enc_err)
            }
            Self::Projection(enc) => {
                opus_projection_encode_float(enc, pcm, frame_size, out).map_err(map_proj_enc_err)
            }
        }
    }

    fn ctl(&mut self, req: OpusMultistreamEncoderCtlRequest<'_>) -> Result<(), OggOpusError> {
        match self {
            Self::Multistream(enc) => {
                opus_multistream_encoder_ctl(enc, req).map_err(map_ms_enc_err)
            }
            Self::Projection(enc) => {
                opus_projection_encoder_ctl(enc, OpusProjectionEncoderCtlRequest::Multistream(req))
                    .map_err(map_proj_enc_err)
            }
        }
    }

    fn stream_ctl(
        &mut self,
        stream_id: usize,
        req: OpusEncoderCtlRequest<'_>,
    ) -> Result<(), OggOpusError> {
        let ms = match self {
            Self::Multistream(enc) => enc,
            Self::Projection(enc) => enc.multistream_encoder(),
        };
        let Some(stream_enc) = ms.encoder_state(stream_id) else {
            return Err(OggOpusError::BadArg);
        };
        opus_encoder_ctl(stream_enc, req).map_err(map_single_ctl_err)
    }

    fn query_lookahead(&mut self) -> Result<i32, OggOpusError> {
        let mut lookahead = 0i32;
        self.ctl(OpusMultistreamEncoderCtlRequest::GetLookahead(
            &mut lookahead,
        ))?;
        Ok(lookahead)
    }

    fn query_final_range(&mut self) -> Result<u32, OggOpusError> {
        let mut range = 0u32;
        self.ctl(OpusMultistreamEncoderCtlRequest::GetFinalRange(&mut range))?;
        Ok(range)
    }
}

#[derive(Debug, Clone)]
struct PendingChain {
    boundary_48k: u64,
    next_tags: OpusTags,
    serial_override: Option<u32>,
    padding_override: Option<i32>,
    gain_override: Option<i16>,
}

type PacketCallback = Box<dyn FnMut(&[u8], u32, bool)>;

/// Pure-Rust Ogg Opus encoder writing RFC 7845 / RFC 8486 streams to any `W: Write` sink.
pub struct OggOpusEncoder<W> {
    writer: W,
    encoder: InnerOpusEncoder,
    ogg_stream: OggStreamState,
    resampler: Option<SincResampler>,
    resampler_output_latency: usize,

    input_sample_rate: u32,
    channels: u8,
    mapping_family: u8,
    mapping: ChannelMapping,
    nb_streams: u8,
    nb_coupled_streams: u8,
    demixing_matrix_gain: i32,

    frame_size: usize,
    decision_delay: i32,
    max_ogg_delay: i32,
    comment_padding: i32,
    serialno: u32,
    used_serials: Vec<u32>,
    header_gain: i16,
    current_tags: OpusTags,

    headers_written: bool,
    current_pre_skip: u16,
    current_link_extra_preskip: usize,
    finished: bool,

    // Unified global 48 kHz timeline and sliding PCM buffer
    pcm_buf: Vec<f32>,
    buf_base_48k: u64,
    link_start_48k: u64,
    encode_cursor_48k: u64,
    encoded_in_link: u64,
    total_input_samples: u64,

    // Rolling input-rate history for LPC tail extrapolation when resampling
    input_tail_hist: Vec<f32>,
    i16_scratch: Vec<f32>,
    packet_scratch: Vec<u8>,

    // Ogg page muxing delay & packet numbering
    page_start_granule: i64,
    last_submitted_granule: i64,
    packets_in_current_page: usize,
    next_packet_no: i64,

    pending_chains: VecDeque<PendingChain>,
    packet_callback: Option<PacketCallback>,
}

impl OggOpusEncoder<PullSink> {
    /// Creates a pull-mode encoder whose complete Ogg pages are retrieved via [`Self::get_page`].
    pub fn new_pull(
        tags: &OpusTags,
        sample_rate: u32,
        channels: u8,
        family: u8,
    ) -> Result<Self, OggOpusError> {
        Self::new_writer(PullSink::default(), tags, sample_rate, channels, family)
    }

    /// Creates a pull-mode encoder with an explicit channel mapping.
    #[allow(clippy::too_many_arguments)]
    pub fn new_pull_with_mapping(
        tags: &OpusTags,
        sample_rate: u32,
        channels: u8,
        family: u8,
        streams: u8,
        coupled_streams: u8,
        mapping: &[u8],
    ) -> Result<Self, OggOpusError> {
        Self::new_with_mapping(
            PullSink::default(),
            tags,
            sample_rate,
            channels,
            family,
            streams,
            coupled_streams,
            mapping,
        )
    }

    /// Pulls the next complete serialized Ogg page. When `flush` is `true`, flushes pending
    /// headers or buffered audio packets if no page is immediately queued.
    pub fn get_page(&mut self, flush: bool) -> Result<Option<Vec<u8>>, OggOpusError> {
        if let Some(page) = self.writer.pop_page() {
            return Ok(Some(page));
        }
        if flush {
            if !self.headers_written {
                self.flush_header()?;
            } else {
                self.flush_ogg_pages()?;
            }
            return Ok(self.writer.pop_page());
        }
        Ok(None)
    }
}

impl<WF, CF> OggOpusEncoder<CallbackSink<WF, CF>>
where
    WF: FnMut(&[u8]) -> std::io::Result<()>,
    CF: FnOnce() -> std::io::Result<()>,
{
    /// Creates a callback-mode encoder delivering serialized Ogg pages to `write_fn`
    /// and finalizing via `close_fn` when [`Self::drain_callbacks`] is called.
    pub fn new_callbacks(
        write_fn: WF,
        close_fn: CF,
        tags: &OpusTags,
        sample_rate: u32,
        channels: u8,
        family: u8,
    ) -> Result<Self, OggOpusError> {
        Self::new_writer(
            CallbackSink::new(write_fn, close_fn),
            tags,
            sample_rate,
            channels,
            family,
        )
    }

    /// Finishes encoding, flushes all remaining Ogg pages, and invokes the close callback.
    pub fn drain_callbacks(mut self) -> Result<(), OggOpusError> {
        self.finish()?;
        self.writer.close()?;
        Ok(())
    }
}

impl<W: Write> OggOpusEncoder<W> {
    /// Creates a new Ogg Opus encoder writing serialized RFC 3533 / RFC 7845 / RFC 8486 pages
    /// into `writer`.
    pub fn new_writer(
        writer: W,
        tags: &OpusTags,
        sample_rate: u32,
        channels: u8,
        family: u8,
    ) -> Result<Self, OggOpusError> {
        if channels == 0 || !(100..=768_000).contains(&sample_rate) {
            return Err(OggOpusError::BadArg);
        }

        let (inner, nb_streams, nb_coupled_streams, mapping, demixing_matrix_gain) = match family {
            0 | 1 | 2 | 255 => {
                if family == 0 && channels > 2 {
                    return Err(OggOpusError::BadArg);
                }
                if family == 1 && channels > 8 {
                    return Err(OggOpusError::BadArg);
                }
                if family == 2 && !is_valid_ambisonics_channels(channels) {
                    return Err(OggOpusError::BadArg);
                }

                let (ms_enc, layout) = opus_multistream_surround_encoder_create(
                    OPUS_RATE as i32,
                    usize::from(channels),
                    family,
                    OPUS_APPLICATION_AUDIO,
                )
                .map_err(map_ms_enc_err)?;

                let streams_u8 = layout.streams as u8;
                let coupled_u8 = layout.coupled_streams as u8;
                let ch_map = match family {
                    0 => ChannelMapping::Family0,
                    1 => ChannelMapping::Family1 {
                        stream_count: streams_u8,
                        coupled_count: coupled_u8,
                        mapping: layout.mapping,
                    },
                    2 => ChannelMapping::Family2 {
                        stream_count: streams_u8,
                        coupled_count: coupled_u8,
                        mapping: layout.mapping,
                    },
                    255 => ChannelMapping::Family255 {
                        stream_count: streams_u8,
                        coupled_count: coupled_u8,
                        mapping: layout.mapping,
                    },
                    _ => return Err(OggOpusError::InvalidMappingFamily(family)),
                };
                (
                    InnerOpusEncoder::Multistream(ms_enc),
                    streams_u8,
                    coupled_u8,
                    ch_map,
                    0i32,
                )
            }
            3 => {
                if !is_valid_ambisonics_channels(channels) {
                    return Err(OggOpusError::BadArg);
                }
                let (mut proj_enc, streams, coupled) = opus_projection_ambisonics_encoder_create(
                    OPUS_RATE as i32,
                    usize::from(channels),
                    3,
                    OPUS_APPLICATION_AUDIO,
                )
                .map_err(map_proj_enc_err)?;

                let mut mat_size = 0usize;
                opus_projection_encoder_ctl(
                    &mut proj_enc,
                    OpusProjectionEncoderCtlRequest::GetDemixingMatrixSize(&mut mat_size),
                )
                .map_err(map_proj_enc_err)?;
                let mut mat_bytes = vec![0u8; mat_size];
                opus_projection_encoder_ctl(
                    &mut proj_enc,
                    OpusProjectionEncoderCtlRequest::GetDemixingMatrix(&mut mat_bytes),
                )
                .map_err(map_proj_enc_err)?;
                let mut mat_gain = 0i32;
                opus_projection_encoder_ctl(
                    &mut proj_enc,
                    OpusProjectionEncoderCtlRequest::GetDemixingMatrixGain(&mut mat_gain),
                )
                .map_err(map_proj_enc_err)?;

                let demixing_matrix: Vec<i16> = mat_bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| i16::from_le_bytes(*c))
                    .collect();

                let ch_map = ChannelMapping::Family3 {
                    stream_count: streams as u8,
                    coupled_count: coupled as u8,
                    demixing_matrix,
                };
                (
                    InnerOpusEncoder::Projection(proj_enc),
                    streams as u8,
                    coupled as u8,
                    ch_map,
                    mat_gain,
                )
            }
            other => return Err(OggOpusError::InvalidMappingFamily(other)),
        };

        Self::finish_construct(
            writer,
            inner,
            tags,
            sample_rate,
            channels,
            family,
            nb_streams,
            nb_coupled_streams,
            mapping,
            demixing_matrix_gain,
        )
    }

    /// Compatibility constructor matching the M5b stub parameter order.
    pub fn new(
        writer: W,
        sample_rate: u32,
        channels: u8,
        family: u8,
        tags: OpusTags,
    ) -> Result<Self, OggOpusError> {
        Self::new_writer(writer, &tags, sample_rate, channels, family)
    }

    /// Creates a new Ogg Opus encoder with an explicit multistream channel mapping.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_mapping(
        writer: W,
        tags: &OpusTags,
        sample_rate: u32,
        channels: u8,
        family: u8,
        streams: u8,
        coupled_streams: u8,
        mapping: &[u8],
    ) -> Result<Self, OggOpusError> {
        if channels == 0 || !(100..=768_000).contains(&sample_rate) {
            return Err(OggOpusError::BadArg);
        }
        if family == 3 {
            return Self::new_writer(writer, tags, sample_rate, channels, 3);
        }
        if !matches!(family, 0 | 1 | 2 | 255) {
            return Err(OggOpusError::InvalidMappingFamily(family));
        }
        if mapping.len() != usize::from(channels) {
            return Err(OggOpusError::BadArg);
        }

        let ch_map = match family {
            0 => {
                if channels > 2 || streams != 1 || coupled_streams != channels.saturating_sub(1) {
                    return Err(OggOpusError::BadArg);
                }
                ChannelMapping::Family0
            }
            1 => ChannelMapping::Family1 {
                stream_count: streams,
                coupled_count: coupled_streams,
                mapping: mapping.to_vec(),
            },
            2 => {
                if !is_valid_ambisonics_channels(channels) {
                    return Err(OggOpusError::BadArg);
                }
                ChannelMapping::Family2 {
                    stream_count: streams,
                    coupled_count: coupled_streams,
                    mapping: mapping.to_vec(),
                }
            }
            255 => ChannelMapping::Family255 {
                stream_count: streams,
                coupled_count: coupled_streams,
                mapping: mapping.to_vec(),
            },
            _ => return Err(OggOpusError::InvalidMappingFamily(family)),
        };

        // Validate head constraints before constructing the codec state.
        let probe_head = OpusHead {
            version: 1,
            channels,
            pre_skip: 312,
            input_sample_rate: sample_rate,
            output_gain: 0,
            mapping_family: family,
            mapping: ch_map.clone(),
        };
        let _ = probe_head.serialize()?;

        let ms_enc = opus_multistream_encoder_create(
            OPUS_RATE as i32,
            usize::from(channels),
            usize::from(streams),
            usize::from(coupled_streams),
            mapping,
            OPUS_APPLICATION_AUDIO,
        )
        .map_err(map_ms_enc_err)?;

        Self::finish_construct(
            writer,
            InnerOpusEncoder::Multistream(ms_enc),
            tags,
            sample_rate,
            channels,
            family,
            streams,
            coupled_streams,
            ch_map,
            0,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_construct(
        writer: W,
        encoder: InnerOpusEncoder,
        tags: &OpusTags,
        sample_rate: u32,
        channels: u8,
        mapping_family: u8,
        nb_streams: u8,
        nb_coupled_streams: u8,
        mapping: ChannelMapping,
        demixing_matrix_gain: i32,
    ) -> Result<Self, OggOpusError> {
        let (resampler, resampler_output_latency) = if sample_rate == OPUS_RATE {
            (None, 0usize)
        } else {
            let r = SincResampler::new(usize::from(channels), sample_rate, OPUS_RATE)?;
            let lat = r.output_latency();
            (Some(r), lat)
        };

        let serialno = next_auto_serial();
        let max_packet_bytes = (usize::from(nb_streams).max(1)) * 4000;

        Ok(Self {
            writer,
            encoder,
            ogg_stream: OggStreamState::new(serialno),
            resampler,
            resampler_output_latency,
            input_sample_rate: sample_rate,
            channels,
            mapping_family,
            mapping,
            nb_streams,
            nb_coupled_streams,
            demixing_matrix_gain,
            frame_size: DEFAULT_FRAME_SIZE,
            decision_delay: DEFAULT_DECISION_DELAY,
            max_ogg_delay: DEFAULT_MAX_OGG_DELAY,
            comment_padding: DEFAULT_COMMENT_PADDING,
            serialno,
            used_serials: vec![serialno],
            header_gain: 0,
            current_tags: tags.clone(),
            headers_written: false,
            current_pre_skip: 0,
            current_link_extra_preskip: resampler_output_latency,
            finished: false,
            pcm_buf: Vec::new(),
            buf_base_48k: 0,
            link_start_48k: resampler_output_latency as u64,
            encode_cursor_48k: 0,
            encoded_in_link: 0,
            total_input_samples: 0,
            input_tail_hist: Vec::new(),
            i16_scratch: Vec::new(),
            packet_scratch: vec![0u8; max_packet_bytes],
            page_start_granule: 0,
            last_submitted_granule: 0,
            packets_in_current_page: 0,
            next_packet_no: 0,
            pending_chains: VecDeque::new(),
            packet_callback: None,
        })
    }

    /// Registers a per-packet callback invoked with `(packet_bytes, final_range, is_header)`.
    pub fn set_packet_callback<F>(&mut self, cb: F)
    where
        F: FnMut(&[u8], u32, bool) + 'static,
    {
        self.packet_callback = Some(Box::new(cb));
    }

    /// Writes `samples_per_channel` interleaved `f32` PCM frames to the encoder.
    pub fn write_float(
        &mut self,
        pcm: &[f32],
        samples_per_channel: usize,
    ) -> Result<(), OggOpusError> {
        if self.finished {
            return Err(OggOpusError::TooLate);
        }
        let ch = usize::from(self.channels);
        let required = samples_per_channel
            .checked_mul(ch)
            .ok_or(OggOpusError::BadArg)?;
        if pcm.len() < required {
            return Err(OggOpusError::BadArg);
        }
        if samples_per_channel == 0 {
            return Ok(());
        }

        const MAX_FINITE_PCM_ABS: f32 = 1.0e6;
        let slice = &pcm[..required];
        let sanitized: Vec<f32>;
        let clean_slice: &[f32] = if slice
            .iter()
            .all(|s| s.is_finite() && s.abs() <= MAX_FINITE_PCM_ABS)
        {
            slice
        } else {
            sanitized = slice
                .iter()
                .map(|&s| {
                    if s.is_finite() {
                        s.clamp(-MAX_FINITE_PCM_ABS, MAX_FINITE_PCM_ABS)
                    } else {
                        0.0
                    }
                })
                .collect();
            &sanitized
        };

        self.total_input_samples = self
            .total_input_samples
            .checked_add(samples_per_channel as u64)
            .ok_or(OggOpusError::BadArg)?;

        if self.resampler.is_some() {
            self.record_input_tail(clean_slice);
            if let Some(resampler) = &mut self.resampler {
                resampler.process_interleaved(clean_slice, &mut self.pcm_buf)?;
            }
        } else {
            self.pcm_buf.extend_from_slice(clean_slice);
        }

        self.process_encoding(false)
    }

    /// Writes `samples_per_channel` interleaved `i16` PCM frames to the encoder.
    pub fn write_i16(
        &mut self,
        pcm: &[i16],
        samples_per_channel: usize,
    ) -> Result<(), OggOpusError> {
        if self.finished {
            return Err(OggOpusError::TooLate);
        }
        let ch = usize::from(self.channels);
        let required = samples_per_channel
            .checked_mul(ch)
            .ok_or(OggOpusError::BadArg)?;
        if pcm.len() < required {
            return Err(OggOpusError::BadArg);
        }
        if samples_per_channel == 0 {
            return Ok(());
        }

        self.i16_scratch.clear();
        self.i16_scratch.reserve(required);
        for &s in &pcm[..required] {
            self.i16_scratch.push(f32::from(s) * (1.0 / 32768.0));
        }
        let scratch = std::mem::take(&mut self.i16_scratch);
        let res = self.write_float(&scratch, samples_per_channel);
        self.i16_scratch = scratch;
        res
    }

    /// Starts a new gaplessly chained logical Ogg Opus link at the current audio position
    /// with new `OpusTags` metadata and a distinct bitstream serial number.
    pub fn continue_new_comments(&mut self, tags: &OpusTags) -> Result<(), OggOpusError> {
        if self.finished {
            return Err(OggOpusError::TooLate);
        }
        let boundary_48k = self.expected_total_48k(self.total_input_samples);
        self.pending_chains.push_back(PendingChain {
            boundary_48k,
            next_tags: tags.clone(),
            serial_override: None,
            padding_override: None,
            gain_override: None,
        });
        self.process_encoding(false)
    }

    /// Compatibility alias for [`Self::continue_new_comments`].
    pub fn chain_current(&mut self, tags: OpusTags) -> Result<(), OggOpusError> {
        self.continue_new_comments(&tags)
    }

    /// Forces immediate emission of the current link's `OpusHead` and `OpusTags` header pages.
    pub fn flush_header(&mut self) -> Result<(), OggOpusError> {
        if self.finished {
            return Err(OggOpusError::TooLate);
        }
        self.emit_headers_if_needed()
    }

    /// Finalizes the stream in-place (extrapolating LPC tail, writing exact EOS granule, and
    /// flushing all remaining Ogg pages). Idempotent if called more than once.
    pub fn finish(&mut self) -> Result<(), OggOpusError> {
        if self.finished {
            return Ok(());
        }

        let final_end_48k = self.expected_total_48k(self.total_input_samples);

        if self.resampler.is_some() {
            let tail_frames = self
                .resampler
                .as_ref()
                .map_or(0, |r| r.half_len() + 16);
            let tail_in = lpc_extrapolate(
                &self.input_tail_hist,
                usize::from(self.channels),
                tail_frames,
            );
            if let Some(resampler) = &mut self.resampler {
                resampler.flush_with_tail(&tail_in, &mut self.pcm_buf)?;
            }
            // Ensure resampled buffer reaches at least `final_end_48k` even on odd rational ratios.
            while self.buf_end_48k() < final_end_48k {
                let extra = vec![0.0f32; 16 * usize::from(self.channels)];
                if let Some(resampler) = &mut self.resampler {
                    resampler.process_interleaved(&extra, &mut self.pcm_buf)?;
                } else {
                    break;
                }
            }
        }

        // Complete any pending chained links first.
        self.process_encoding(true)?;

        // Finalize the last (current) link.
        self.emit_headers_if_needed()?;

        let link_duration_48k = final_end_48k.saturating_sub(self.link_start_48k);
        let eos_granule_u64 = link_duration_48k
            .checked_add(u64::from(self.current_pre_skip))
            .ok_or(OggOpusError::BadTimestamp)?;
        let eos_granule = i64::try_from(eos_granule_u64).map_err(|_| OggOpusError::BadTimestamp)?;

        let remaining_samples = eos_granule_u64.saturating_sub(self.encoded_in_link);
        let frames_to_emit = if remaining_samples == 0 {
            1u64
        } else {
            remaining_samples.div_ceil(self.frame_size as u64)
        };
        let samples_to_encode = frames_to_emit * (self.frame_size as u64);
        let target_buf_end = self.encode_cursor_48k + samples_to_encode;

        if self.buf_end_48k() < target_buf_end {
            let pad_frames = (target_buf_end - self.buf_end_48k()) as usize;
            let tail = lpc_extrapolate(&self.pcm_buf, usize::from(self.channels), pad_frames);
            self.pcm_buf.extend_from_slice(&tail);
        }

        for frame_idx in 0..frames_to_emit {
            let is_last = frame_idx + 1 == frames_to_emit;
            let granule = if is_last {
                eos_granule
            } else {
                (self.encoded_in_link + self.frame_size as u64) as i64
            };
            self.encode_one_frame_from_buf(granule, is_last)?;
        }

        self.flush_ogg_pages()?;
        self.writer.flush()?;
        self.finished = true;
        Ok(())
    }

    /// Finalizes encoding, flushes all remaining Ogg pages, and returns the underlying writer.
    pub fn drain(mut self) -> Result<W, OggOpusError> {
        self.finish()?;
        Ok(self.writer)
    }

    /// Executes a container or codec [`OpeCtl`] request.
    pub fn ctl(&mut self, req: OpeCtl) -> Result<i32, OggOpusError> {
        match req {
            OpeCtl::SetDecisionDelay(v) => {
                if v < 0 {
                    return Err(OggOpusError::BadArg);
                }
                self.decision_delay = v;
                Ok(0)
            }
            OpeCtl::GetDecisionDelay => Ok(self.decision_delay),
            OpeCtl::SetMuxingDelay(v) => {
                if v < 0 {
                    return Err(OggOpusError::BadArg);
                }
                self.max_ogg_delay = v;
                Ok(0)
            }
            OpeCtl::GetMuxingDelay => Ok(self.max_ogg_delay),
            OpeCtl::SetCommentPadding(v) => {
                if v < 0 {
                    return Err(OggOpusError::BadArg);
                }
                if let Some(pending) = self.pending_chains.back_mut() {
                    pending.padding_override = Some(v);
                    return Ok(0);
                }
                if self.headers_written {
                    return Err(OggOpusError::TooLate);
                }
                self.comment_padding = v;
                Ok(0)
            }
            OpeCtl::GetCommentPadding => Ok(self
                .pending_chains
                .back()
                .and_then(|c| c.padding_override)
                .unwrap_or(self.comment_padding)),
            OpeCtl::SetSerialno(s) => {
                if let Some(pending) = self.pending_chains.back_mut() {
                    pending.serial_override = Some(s);
                    return Ok(0);
                }
                if self.headers_written {
                    return Err(OggOpusError::TooLate);
                }
                self.serialno = s;
                self.ogg_stream.reset_with_serial(s);
                if let Some(last) = self.used_serials.last_mut() {
                    *last = s;
                }
                Ok(0)
            }
            OpeCtl::GetSerialno => Ok(self
                .pending_chains
                .back()
                .and_then(|c| c.serial_override)
                .unwrap_or(self.serialno) as i32),
            OpeCtl::SetHeaderGain(g) => {
                if let Some(pending) = self.pending_chains.back_mut() {
                    pending.gain_override = Some(g);
                    return Ok(0);
                }
                if self.headers_written {
                    return Err(OggOpusError::TooLate);
                }
                self.header_gain = g;
                Ok(0)
            }
            OpeCtl::GetHeaderGain => Ok(i32::from(
                self.pending_chains
                    .back()
                    .and_then(|c| c.gain_override)
                    .unwrap_or(self.header_gain),
            )),
            OpeCtl::GetNbStreams => Ok(i32::from(self.nb_streams)),
            OpeCtl::GetNbCoupledStreams => Ok(i32::from(self.nb_coupled_streams)),
            OpeCtl::SetApplication(v) => {
                if self.headers_written {
                    return Err(OggOpusError::TooLate);
                }
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::SetApplication(v))?;
                Ok(0)
            }
            OpeCtl::GetApplication => {
                let mut v = 0;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::GetApplication(&mut v))?;
                Ok(v)
            }
            OpeCtl::SetBitrate(v) => {
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::SetBitrate(v))?;
                Ok(0)
            }
            OpeCtl::GetBitrate => {
                let mut v = 0;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::GetBitrate(&mut v))?;
                Ok(v)
            }
            OpeCtl::SetMaxBandwidth(v) => {
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::SetMaxBandwidth(v))?;
                Ok(0)
            }
            OpeCtl::GetMaxBandwidth => {
                let mut v = 0;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::GetMaxBandwidth(&mut v))?;
                Ok(v)
            }
            OpeCtl::SetBandwidth(v) => {
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::SetBandwidth(v))?;
                Ok(0)
            }
            OpeCtl::GetBandwidth => {
                let mut v = 0;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::GetBandwidth(&mut v))?;
                Ok(v)
            }
            OpeCtl::SetVbr(v) => {
                if !(0..=1).contains(&v) {
                    return Err(OggOpusError::BadArg);
                }
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::SetVbr(v != 0))?;
                Ok(0)
            }
            OpeCtl::GetVbr => {
                let mut v = false;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::GetVbr(&mut v))?;
                Ok(i32::from(v))
            }
            OpeCtl::SetVbrConstraint(v) => {
                if !(0..=1).contains(&v) {
                    return Err(OggOpusError::BadArg);
                }
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::SetVbrConstraint(v != 0))?;
                Ok(0)
            }
            OpeCtl::GetVbrConstraint => {
                let mut v = false;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::GetVbrConstraint(&mut v))?;
                Ok(i32::from(v))
            }
            OpeCtl::SetComplexity(v) => {
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::SetComplexity(v))?;
                Ok(0)
            }
            OpeCtl::GetComplexity => {
                let mut v = 0;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::GetComplexity(&mut v))?;
                Ok(v)
            }
            OpeCtl::SetSignal(v) => {
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::SetSignal(v))?;
                Ok(0)
            }
            OpeCtl::GetSignal => {
                let mut v = 0;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::GetSignal(&mut v))?;
                Ok(v)
            }
            OpeCtl::SetForceChannels(v) => {
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::SetForceChannels(v))?;
                Ok(0)
            }
            OpeCtl::GetForceChannels => {
                let mut v = 0;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::GetForceChannels(&mut v))?;
                Ok(v)
            }
            OpeCtl::SetInbandFec(v) => {
                if !(0..=1).contains(&v) {
                    return Err(OggOpusError::BadArg);
                }
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::SetInbandFec(v != 0))?;
                Ok(0)
            }
            OpeCtl::GetInbandFec => {
                let mut v = false;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::GetInbandFec(&mut v))?;
                Ok(i32::from(v))
            }
            OpeCtl::SetPacketLossPerc(v) => {
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::SetPacketLossPerc(v))?;
                Ok(0)
            }
            OpeCtl::GetPacketLossPerc => {
                let mut v = 0;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::GetPacketLossPerc(&mut v))?;
                Ok(v)
            }
            OpeCtl::SetDtx(v) => {
                if !(0..=1).contains(&v) {
                    return Err(OggOpusError::BadArg);
                }
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::SetDtx(v != 0))?;
                Ok(0)
            }
            OpeCtl::GetDtx => {
                let mut v = false;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::GetDtx(&mut v))?;
                Ok(i32::from(v))
            }
            OpeCtl::SetLsbDepth(v) => {
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::SetLsbDepth(v))?;
                Ok(0)
            }
            OpeCtl::GetLsbDepth => {
                let mut v = 0;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::GetLsbDepth(&mut v))?;
                Ok(v)
            }
            OpeCtl::SetExpertFrameDuration(v) => {
                let new_fs = framesize_from_expert_ctl(v)?;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::SetExpertFrameDuration(v))?;
                self.frame_size = new_fs;
                Ok(0)
            }
            OpeCtl::GetExpertFrameDuration => {
                let mut v = 0;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::GetExpertFrameDuration(
                    &mut v,
                ))?;
                Ok(v)
            }
            OpeCtl::SetPredictionDisabled(v) => {
                if !(0..=1).contains(&v) {
                    return Err(OggOpusError::BadArg);
                }
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::SetPredictionDisabled(
                    v != 0,
                ))?;
                Ok(0)
            }
            OpeCtl::GetPredictionDisabled => {
                let mut v = false;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::GetPredictionDisabled(
                    &mut v,
                ))?;
                Ok(i32::from(v))
            }
            OpeCtl::SetPhaseInversionDisabled(v) => {
                if !(0..=1).contains(&v) {
                    return Err(OggOpusError::BadArg);
                }
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::SetPhaseInversionDisabled(
                    v != 0,
                ))?;
                Ok(0)
            }
            OpeCtl::GetPhaseInversionDisabled => {
                let mut v = false;
                self.opus_ctl(OpusMultistreamEncoderCtlRequest::GetPhaseInversionDisabled(
                    &mut v,
                ))?;
                Ok(i32::from(v))
            }
            OpeCtl::GetFinalRange => {
                let r = self.encoder.query_final_range()?;
                Ok(r as i32)
            }
            OpeCtl::GetLookahead => self.encoder.query_lookahead(),
            OpeCtl::SetRawCtl(id, val) => {
                self.ctl_int(None, id, val)?;
                Ok(0)
            }
            OpeCtl::GetRawCtl(id) => self.get_ctl_int(id),
        }
    }

    /// Forwards a strongly-typed multistream encoder CTL request directly to the underlying Opus
    /// encoder, keeping `frame_size` and header-emission invariants synchronized.
    pub fn opus_ctl(
        &mut self,
        req: OpusMultistreamEncoderCtlRequest<'_>,
    ) -> Result<(), OggOpusError> {
        match req {
            OpusMultistreamEncoderCtlRequest::SetApplication(v) => {
                if self.headers_written {
                    return Err(OggOpusError::TooLate);
                }
                self.encoder
                    .ctl(OpusMultistreamEncoderCtlRequest::SetApplication(v))
            }
            OpusMultistreamEncoderCtlRequest::SetExpertFrameDuration(v) => {
                let new_fs = framesize_from_expert_ctl(v)?;
                self.encoder
                    .ctl(OpusMultistreamEncoderCtlRequest::SetExpertFrameDuration(v))?;
                self.frame_size = new_fs;
                Ok(())
            }
            other => self.encoder.ctl(other),
        }
    }

    /// Forwards a per-stream Opus encoder CTL to elementary stream `stream_id`.
    pub fn stream_opus_ctl(
        &mut self,
        stream_id: usize,
        req: OpusEncoderCtlRequest<'_>,
    ) -> Result<(), OggOpusError> {
        if let OpusEncoderCtlRequest::SetApplication(_) = req {
            if self.headers_written {
                return Err(OggOpusError::TooLate);
            }
        }
        self.encoder.stream_ctl(stream_id, req)
    }

    /// Dispatches numeric `opusenc --set-ctl-int [stream:]ID=VAL` container and codec CTLs.
    pub fn ctl_int(
        &mut self,
        stream_id: Option<usize>,
        request_id: i32,
        value: i32,
    ) -> Result<(), OggOpusError> {
        if let Some(sid) = stream_id {
            let req = match request_id {
                4000 => OpusEncoderCtlRequest::SetApplication(value),
                4002 => OpusEncoderCtlRequest::SetBitrate(value),
                4004 => OpusEncoderCtlRequest::SetMaxBandwidth(value),
                4006 => {
                    if !(0..=1).contains(&value) {
                        return Err(OggOpusError::BadArg);
                    }
                    OpusEncoderCtlRequest::SetVbr(value != 0)
                }
                4008 => OpusEncoderCtlRequest::SetBandwidth(value),
                4010 => OpusEncoderCtlRequest::SetComplexity(value),
                4012 => {
                    if !(0..=1).contains(&value) {
                        return Err(OggOpusError::BadArg);
                    }
                    OpusEncoderCtlRequest::SetInbandFec(value != 0)
                }
                4014 => OpusEncoderCtlRequest::SetPacketLossPerc(value),
                4016 => {
                    if !(0..=1).contains(&value) {
                        return Err(OggOpusError::BadArg);
                    }
                    OpusEncoderCtlRequest::SetDtx(value != 0)
                }
                4020 => {
                    if !(0..=1).contains(&value) {
                        return Err(OggOpusError::BadArg);
                    }
                    OpusEncoderCtlRequest::SetVbrConstraint(value != 0)
                }
                4022 => OpusEncoderCtlRequest::SetForceChannels(value),
                4024 => OpusEncoderCtlRequest::SetSignal(value),
                4036 => OpusEncoderCtlRequest::SetLsbDepth(value),
                4040 => {
                    let _ = framesize_from_expert_ctl(value)?;
                    OpusEncoderCtlRequest::SetExpertFrameDuration(value)
                }
                4042 => {
                    if !(0..=1).contains(&value) {
                        return Err(OggOpusError::BadArg);
                    }
                    OpusEncoderCtlRequest::SetPredictionDisabled(value != 0)
                }
                4046 => {
                    if !(0..=1).contains(&value) {
                        return Err(OggOpusError::BadArg);
                    }
                    OpusEncoderCtlRequest::SetPhaseInversionDisabled(value != 0)
                }
                4052 => OpusEncoderCtlRequest::SetDredDuration(value),
                11002 => OpusEncoderCtlRequest::SetForceMode(value),
                _ => return Err(OggOpusError::Unimplemented),
            };
            return self.stream_opus_ctl(sid, req);
        }

        match request_id {
            14000 => {
                self.ctl(OpeCtl::SetDecisionDelay(value))?;
                Ok(())
            }
            14002 => {
                self.ctl(OpeCtl::SetMuxingDelay(value))?;
                Ok(())
            }
            14004 => {
                self.ctl(OpeCtl::SetCommentPadding(value))?;
                Ok(())
            }
            14006 => {
                self.ctl(OpeCtl::SetSerialno(value as u32))?;
                Ok(())
            }
            14010 => {
                let gain = i16::try_from(value).map_err(|_| OggOpusError::BadArg)?;
                self.ctl(OpeCtl::SetHeaderGain(gain))?;
                Ok(())
            }
            4000 => {
                self.ctl(OpeCtl::SetApplication(value))?;
                Ok(())
            }
            4002 => {
                self.ctl(OpeCtl::SetBitrate(value))?;
                Ok(())
            }
            4004 => {
                self.ctl(OpeCtl::SetMaxBandwidth(value))?;
                Ok(())
            }
            4006 => {
                self.ctl(OpeCtl::SetVbr(value))?;
                Ok(())
            }
            4008 => {
                self.ctl(OpeCtl::SetBandwidth(value))?;
                Ok(())
            }
            4010 => {
                self.ctl(OpeCtl::SetComplexity(value))?;
                Ok(())
            }
            4012 => {
                self.ctl(OpeCtl::SetInbandFec(value))?;
                Ok(())
            }
            4014 => {
                self.ctl(OpeCtl::SetPacketLossPerc(value))?;
                Ok(())
            }
            4016 => {
                self.ctl(OpeCtl::SetDtx(value))?;
                Ok(())
            }
            4020 => {
                self.ctl(OpeCtl::SetVbrConstraint(value))?;
                Ok(())
            }
            4022 => {
                self.ctl(OpeCtl::SetForceChannels(value))?;
                Ok(())
            }
            4024 => {
                self.ctl(OpeCtl::SetSignal(value))?;
                Ok(())
            }
            4036 => {
                self.ctl(OpeCtl::SetLsbDepth(value))?;
                Ok(())
            }
            4040 => {
                self.ctl(OpeCtl::SetExpertFrameDuration(value))?;
                Ok(())
            }
            4042 => {
                self.ctl(OpeCtl::SetPredictionDisabled(value))?;
                Ok(())
            }
            4046 => {
                self.ctl(OpeCtl::SetPhaseInversionDisabled(value))?;
                Ok(())
            }
            4052 => self
                .opus_ctl(OpusMultistreamEncoderCtlRequest::SetDredDuration(value)),
            11002 => self
                .opus_ctl(OpusMultistreamEncoderCtlRequest::SetForceMode(value)),
            _ => Err(OggOpusError::Unimplemented),
        }
    }

    fn get_ctl_int(&mut self, request_id: i32) -> Result<i32, OggOpusError> {
        match request_id {
            14001 => self.ctl(OpeCtl::GetDecisionDelay),
            14003 => self.ctl(OpeCtl::GetMuxingDelay),
            14005 => self.ctl(OpeCtl::GetCommentPadding),
            14007 => self.ctl(OpeCtl::GetSerialno),
            14011 => self.ctl(OpeCtl::GetHeaderGain),
            14013 => self.ctl(OpeCtl::GetNbStreams),
            14015 => self.ctl(OpeCtl::GetNbCoupledStreams),
            4001 => self.ctl(OpeCtl::GetApplication),
            4003 => self.ctl(OpeCtl::GetBitrate),
            4005 => self.ctl(OpeCtl::GetMaxBandwidth),
            4007 => self.ctl(OpeCtl::GetVbr),
            4009 => self.ctl(OpeCtl::GetBandwidth),
            4011 => self.ctl(OpeCtl::GetComplexity),
            4013 => self.ctl(OpeCtl::GetInbandFec),
            4015 => self.ctl(OpeCtl::GetPacketLossPerc),
            4017 => self.ctl(OpeCtl::GetDtx),
            4021 => self.ctl(OpeCtl::GetVbrConstraint),
            4023 => self.ctl(OpeCtl::GetForceChannels),
            4025 => self.ctl(OpeCtl::GetSignal),
            4027 => self.ctl(OpeCtl::GetLookahead),
            4029 => Ok(OPUS_RATE as i32),
            4031 => self.ctl(OpeCtl::GetFinalRange),
            4037 => self.ctl(OpeCtl::GetLsbDepth),
            4041 => self.ctl(OpeCtl::GetExpertFrameDuration),
            4043 => self.ctl(OpeCtl::GetPredictionDisabled),
            4047 => self.ctl(OpeCtl::GetPhaseInversionDisabled),
            _ => Err(OggOpusError::Unimplemented),
        }
    }

    fn record_input_tail(&mut self, slice: &[f32]) {
        let ch = usize::from(self.channels);
        let max_samples = LPC_HISTORY_SAMPLES * ch;
        if slice.len() >= max_samples {
            self.input_tail_hist.clear();
            self.input_tail_hist
                .extend_from_slice(&slice[slice.len() - max_samples..]);
        } else {
            self.input_tail_hist.extend_from_slice(slice);
            if self.input_tail_hist.len() > max_samples {
                let excess = self.input_tail_hist.len() - max_samples;
                self.input_tail_hist.drain(..excess);
            }
        }
    }

    fn buf_end_48k(&self) -> u64 {
        let ch = usize::from(self.channels);
        self.buf_base_48k + (self.pcm_buf.len() / ch) as u64
    }

    fn expected_total_48k(&self, input_samples: u64) -> u64 {
        if self.input_sample_rate == OPUS_RATE {
            input_samples
        } else {
            let num = u128::from(input_samples) * u128::from(OPUS_RATE)
                + u128::from(self.input_sample_rate / 2);
            let converted = (num / u128::from(self.input_sample_rate)) as u64;
            (self.resampler_output_latency as u64).saturating_add(converted)
        }
    }

    fn emit_headers_if_needed(&mut self) -> Result<(), OggOpusError> {
        if self.headers_written {
            return Ok(());
        }

        let lookahead = self.encoder.query_lookahead()?.max(0) as usize;
        let pre_skip = lookahead
            .saturating_add(self.current_link_extra_preskip)
            .min(usize::from(u16::MAX)) as u16;
        self.current_pre_skip = pre_skip;

        let effective_gain = (i32::from(self.header_gain) + self.demixing_matrix_gain)
            .clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;

        let head = OpusHead {
            version: 1,
            channels: self.channels,
            pre_skip,
            input_sample_rate: self.input_sample_rate,
            output_gain: effective_gain,
            mapping_family: self.mapping_family,
            mapping: self.mapping.clone(),
        };

        let head_bytes = head.serialize()?;
        let tags_bytes = self
            .current_tags
            .serialize(self.comment_padding.max(0) as usize)?;

        if let Some(cb) = &mut self.packet_callback {
            cb(&head_bytes, 0, true);
        }
        let head_pkt = OggPacket {
            data: head_bytes,
            bos: true,
            eos: false,
            granule_position: 0,
            packet_no: 0,
        };
        self.ogg_stream.packet_in(&head_pkt)?;
        self.flush_ogg_pages()?;

        if let Some(cb) = &mut self.packet_callback {
            cb(&tags_bytes, 0, true);
        }
        let tags_pkt = OggPacket {
            data: tags_bytes,
            bos: false,
            eos: false,
            granule_position: 0,
            packet_no: 1,
        };
        self.ogg_stream.packet_in(&tags_pkt)?;
        self.flush_ogg_pages()?;

        self.next_packet_no = 2;
        self.page_start_granule = 0;
        self.last_submitted_granule = 0;
        self.packets_in_current_page = 0;
        self.headers_written = true;
        Ok(())
    }

    fn process_encoding(&mut self, flushing: bool) -> Result<(), OggOpusError> {
        loop {
            if let Some(chain_boundary) = self.pending_chains.front().map(|c| c.boundary_48k) {
                self.emit_headers_if_needed()?;

                let link_duration = chain_boundary.saturating_sub(self.link_start_48k);
                let eos_granule_u64 = link_duration
                    .checked_add(u64::from(self.current_pre_skip))
                    .ok_or(OggOpusError::BadTimestamp)?;
                let eos_granule =
                    i64::try_from(eos_granule_u64).map_err(|_| OggOpusError::BadTimestamp)?;

                let remaining_samples = eos_granule_u64.saturating_sub(self.encoded_in_link);
                let frames_remaining = if remaining_samples == 0 {
                    1u64
                } else {
                    remaining_samples.div_ceil(self.frame_size as u64)
                };

                // Encode all non-final frames of this link whose samples are already available.
                let mut left = frames_remaining;
                while left > 1 && self.buf_end_48k() >= self.encode_cursor_48k + self.frame_size as u64
                {
                    let granule = (self.encoded_in_link + self.frame_size as u64) as i64;
                    self.encode_one_frame_from_buf(granule, false)?;
                    left -= 1;
                }

                if left > 1 {
                    if !flushing {
                        return Ok(());
                    }
                    while left > 1 {
                        let granule = (self.encoded_in_link + self.frame_size as u64) as i64;
                        self.encode_one_frame_with_temp_pad(granule, false)?;
                        left -= 1;
                    }
                }

                // Now left == 1: emit the EOS frame of this link.
                if self.buf_end_48k() >= self.encode_cursor_48k + self.frame_size as u64 {
                    self.encode_one_frame_from_buf(eos_granule, true)?;
                } else if flushing {
                    self.encode_one_frame_with_temp_pad(eos_granule, true)?;
                } else {
                    // Wait for Link 2's actual audio to fill the lookahead/frame tail!
                    return Ok(());
                }

                self.flush_ogg_pages()?;
                self.transition_to_next_chain()?;
                continue;
            }

            // Normal streaming within the current link.
            if flushing {
                return Ok(());
            }

            let hold = self.decision_delay.max(0) as u64;
            let frame_u64 = self.frame_size as u64;
            let mut progressed = false;
            while self.buf_end_48k() >= self.encode_cursor_48k + frame_u64 + hold {
                self.emit_headers_if_needed()?;
                let granule = (self.encoded_in_link + frame_u64) as i64;
                self.encode_one_frame_from_buf(granule, false)?;
                progressed = true;
            }
            if progressed {
                self.compact_pcm_buf();
            }
            return Ok(());
        }
    }

    fn transition_to_next_chain(&mut self) -> Result<(), OggOpusError> {
        let Some(chain) = self.pending_chains.pop_front() else {
            return Ok(());
        };

        let lookahead = self.encoder.query_lookahead()?.max(0) as u64;
        let max_avail = chain.boundary_48k.saturating_sub(self.buf_base_48k);
        let max_preroll_u16 = u64::from(u16::MAX).saturating_sub(lookahead);
        let preroll = max_avail.min(CHAIN_PREROLL_SAMPLES).min(max_preroll_u16);

        // Reset Opus DSP state while preserving user-configured CTLs.
        self.encoder
            .ctl(OpusMultistreamEncoderCtlRequest::ResetState)?;

        let next_serial = if let Some(s) = chain.serial_override {
            s
        } else {
            let mut candidate = self.serialno.wrapping_add(1);
            while candidate == 0 || self.used_serials.contains(&candidate) {
                candidate = candidate.wrapping_add(1);
            }
            candidate
        };
        self.serialno = next_serial;
        if !self.used_serials.contains(&next_serial) {
            self.used_serials.push(next_serial);
        }

        self.ogg_stream.reset_with_serial(next_serial);
        self.current_tags = chain.next_tags;
        if let Some(pad) = chain.padding_override {
            self.comment_padding = pad;
        }
        if let Some(gain) = chain.gain_override {
            self.header_gain = gain;
        }

        self.link_start_48k = chain.boundary_48k;
        self.encode_cursor_48k = chain.boundary_48k - preroll;
        self.current_link_extra_preskip = preroll as usize;
        self.encoded_in_link = 0;
        self.headers_written = false;
        self.page_start_granule = 0;
        self.last_submitted_granule = 0;
        self.packets_in_current_page = 0;
        self.next_packet_no = 0;

        self.compact_pcm_buf();
        Ok(())
    }

    fn encode_one_frame_from_buf(&mut self, granule: i64, eos: bool) -> Result<(), OggOpusError> {
        let ch = usize::from(self.channels);
        let start_frame = (self.encode_cursor_48k - self.buf_base_48k) as usize;
        let start_sample = start_frame * ch;
        let end_sample = start_sample + self.frame_size * ch;

        let encoded_len = self.encoder.encode_float(
            &self.pcm_buf[start_sample..end_sample],
            self.frame_size,
            &mut self.packet_scratch,
        )?;
        self.encode_cursor_48k += self.frame_size as u64;
        self.encoded_in_link += self.frame_size as u64;

        self.submit_audio_packet(encoded_len, granule, eos)
    }

    fn encode_one_frame_with_temp_pad(
        &mut self,
        granule: i64,
        eos: bool,
    ) -> Result<(), OggOpusError> {
        let ch = usize::from(self.channels);
        let mut frame = Vec::with_capacity(self.frame_size * ch);

        let avail = self.buf_end_48k().saturating_sub(self.encode_cursor_48k) as usize;
        let real_frames = avail.min(self.frame_size);
        if real_frames > 0 {
            let start_frame = (self.encode_cursor_48k - self.buf_base_48k) as usize;
            frame.extend_from_slice(
                &self.pcm_buf[start_frame * ch..(start_frame + real_frames) * ch],
            );
        }
        let missing = self.frame_size - real_frames;
        if missing > 0 {
            let tail = lpc_extrapolate(&self.pcm_buf, ch, missing);
            frame.extend_from_slice(&tail);
        }

        let encoded_len =
            self.encoder
                .encode_float(&frame, self.frame_size, &mut self.packet_scratch)?;
        self.encode_cursor_48k += self.frame_size as u64;
        self.encoded_in_link += self.frame_size as u64;

        self.submit_audio_packet(encoded_len, granule, eos)
    }

    fn submit_audio_packet(
        &mut self,
        encoded_len: usize,
        granule: i64,
        eos: bool,
    ) -> Result<(), OggOpusError> {
        let final_range = self.encoder.query_final_range()?;
        let pkt_bytes = self.packet_scratch[..encoded_len].to_vec();

        if let Some(cb) = &mut self.packet_callback {
            cb(&pkt_bytes, final_range, false);
        }

        // Enforce `max_ogg_delay` BEFORE adding this packet so page duration never exceeds limit.
        if !eos
            && self.packets_in_current_page > 0
            && self.max_ogg_delay >= 0
            && (granule - self.page_start_granule) > i64::from(self.max_ogg_delay)
        {
            self.flush_ogg_pages()?;
        }

        let pkt = OggPacket {
            data: pkt_bytes,
            bos: false,
            eos,
            granule_position: granule,
            packet_no: self.next_packet_no,
        };
        self.next_packet_no += 1;
        self.ogg_stream.packet_in(&pkt)?;
        self.packets_in_current_page += 1;
        self.last_submitted_granule = granule;

        // Drain any auto-emitted pages (`>= 4096` B or `255` segments).
        while let Some(page) = self.ogg_stream.page_out()? {
            self.write_ogg_page(&page)?;
            if page.granule_position >= 0 {
                self.page_start_granule = page.granule_position;
                self.packets_in_current_page = 0;
            }
        }

        // Flush immediately on EOS, `max_ogg_delay == 0`, or once page reaches `max_ogg_delay`.
        if eos
            || self.max_ogg_delay == 0
            || (self.packets_in_current_page > 0
                && (granule - self.page_start_granule) >= i64::from(self.max_ogg_delay))
        {
            self.flush_ogg_pages()?;
        }

        Ok(())
    }

    fn flush_ogg_pages(&mut self) -> Result<(), OggOpusError> {
        while let Some(page) = self.ogg_stream.flush()? {
            self.write_ogg_page(&page)?;
            if page.granule_position >= 0 {
                self.page_start_granule = page.granule_position;
            }
            self.packets_in_current_page = 0;
        }
        Ok(())
    }

    fn write_ogg_page(&mut self, page: &OggPage) -> Result<(), OggOpusError> {
        let bytes = page.serialize()?;
        self.writer.write_all(&bytes)?;
        Ok(())
    }

    fn compact_pcm_buf(&mut self) {
        let keep_margin = CHAIN_PREROLL_SAMPLES + LPC_HISTORY_SAMPLES as u64;
        let mut keep_from = self
            .encode_cursor_48k
            .min(self.buf_end_48k())
            .saturating_sub(keep_margin);
        if let Some(pending) = self.pending_chains.front() {
            keep_from = keep_from.min(pending.boundary_48k.saturating_sub(keep_margin));
        }

        if keep_from > self.buf_base_48k + 4096 {
            let drop_frames = (keep_from - self.buf_base_48k) as usize;
            let ch = usize::from(self.channels);
            let drop_samples = (drop_frames * ch).min(self.pcm_buf.len());
            let actual_frames = drop_samples / ch;
            if actual_frames > 0 {
                self.pcm_buf.drain(..actual_frames * ch);
                self.buf_base_48k += actual_frames as u64;
            }
        }
    }
}

/// 8th-order Levinson-Durbin LPC tail extrapolation per channel with bandwidth expansion
/// (`gamma = 0.99`) so MDCT lookahead and frame-completion padding avoid step discontinuities.
fn lpc_extrapolate(interleaved_hist: &[f32], channels: usize, pad_frames: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; pad_frames * channels];
    if pad_frames == 0 || channels == 0 {
        return out;
    }

    let total_frames = interleaved_hist.len() / channels;
    let n = total_frames.min(LPC_HISTORY_SAMPLES);
    if n < 16 {
        return out;
    }
    let start_frame = total_frames - n;

    let mut ch_hist = vec![0.0f64; n];
    for c in 0..channels {
        for i in 0..n {
            let s = f64::from(interleaved_hist[(start_frame + i) * channels + c]);
            ch_hist[i] = if s.is_finite() { s } else { 0.0 };
        }

        // Autocorrelation r[0..=LPC_ORDER]
        let mut r = [0.0f64; LPC_ORDER + 1];
        for (lag, r_lag) in r.iter_mut().enumerate() {
            let mut acc = 0.0f64;
            for i in lag..n {
                acc += ch_hist[i] * ch_hist[i - lag];
            }
            *r_lag = acc;
        }
        if r[0] <= 1e-12 || !r[0].is_finite() {
            continue;
        }
        // White-noise regularization guarantees strict positive-definiteness.
        r[0] *= 1.0001;

        // Levinson-Durbin recursion
        let mut a = [0.0f64; LPC_ORDER + 1];
        let mut a_prev = [0.0f64; LPC_ORDER + 1];
        let mut err = r[0];
        let mut ok = true;

        for m in 1..=LPC_ORDER {
            let mut num = r[m];
            for j in 1..m {
                num += a_prev[j] * r[m - j];
            }
            if err.abs() <= 1e-18 || !err.is_finite() {
                ok = false;
                break;
            }
            let k = (-num / err).clamp(-0.999, 0.999);
            a[m] = k;
            for j in 1..m {
                a[j] = a_prev[j] + k * a_prev[m - j];
            }
            err *= 1.0 - k * k;
            if err <= 1e-18 || !err.is_finite() {
                ok = false;
                break;
            }
            a_prev[1..=m].copy_from_slice(&a[1..=m]);
        }
        if !ok {
            continue;
        }

        // Bandwidth expansion (`gamma = 0.99`) ensures strict pole radius < 0.99.
        let mut gamma_pow = 0.99f64;
        for coef in a.iter_mut().skip(1) {
            *coef *= gamma_pow;
            gamma_pow *= 0.99;
        }

        // Rolling state initialized from the last `LPC_ORDER` samples.
        let mut mem = [0.0f64; LPC_ORDER];
        mem.copy_from_slice(&ch_hist[n - LPC_ORDER..n]);

        for f in 0..pad_frames {
            let mut pred = 0.0f64;
            for j in 1..=LPC_ORDER {
                pred -= a[j] * mem[LPC_ORDER - j];
            }
            let clamped = if pred.is_finite() {
                pred.clamp(-2.0, 2.0)
            } else {
                0.0
            };
            out[f * channels + c] = clamped as f32;
            mem.copy_within(1..LPC_ORDER, 0);
            mem[LPC_ORDER - 1] = clamped;
        }
    }

    out
}
