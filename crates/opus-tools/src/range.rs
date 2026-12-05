//! `--save-range` diagnostic helpers for single-stream, multistream, projection, and chained
//! Ogg Opus streams in both `opusenc` and `opusdec`.

use std::io::{Read, Write};

use ogg_core::{OggStreamState, OggSyncState};
use ogg_opus::{ChannelMapping, OggOpusError, OpusHead, OPUS_HEAD_MAGIC};
use opus_dsp_util::RangeDiagWriter;
use opus_rs::c_style_api::opus_decoder::{opus_decoder_ctl, OpusDecoderCtlRequest};
use opus_rs::c_style_api::opus_multistream::{
    opus_multistream_decode_float, opus_multistream_decoder_create, OpusMultistreamDecoder,
};
use opus_rs::c_style_api::projection::{
    opus_projection_decode_float, opus_projection_decoder_create, OpusProjectionDecoder,
};
use opus_rs::opus_packet_get_nb_samples;

const OPUS_RATE: u32 = 48_000;
const MAX_FRAME_SAMPLES: usize = 5760;

/// Default deterministic PRNG seed matching `ogg_opus::OggOpusFile`'s simulated packet loss.
pub const DEFAULT_PLC_SEED: u64 = 0x9E37_79B9_7F4A_7C15;

fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    if x == 0 {
        x = DEFAULT_PLC_SEED;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

enum ShadowInner {
    Multistream(OpusMultistreamDecoder<'static>),
    Projection(OpusProjectionDecoder<'static>),
}

/// Shadow multistream/projection decoder used to extract exact per-elementary-stream
/// `OPUS_GET_FINAL_RANGE` values for `--save-range`.
pub struct ShadowRangeDecoder {
    inner: ShadowInner,
    channels: usize,
    nb_streams: usize,
    scratch: Vec<f32>,
}

impl ShadowRangeDecoder {
    /// Creates a shadow decoder matching `head` (supports Families 0, 1, 2, 3, and 255).
    pub fn from_head(head: &OpusHead) -> Result<Self, String> {
        let ch = usize::from(head.channels);
        let (inner, nb_streams) = match &head.mapping {
            ChannelMapping::Family0 => {
                let mapping: &[u8] = if ch == 1 { &[0] } else { &[0, 1] };
                let dec = opus_multistream_decoder_create(
                    OPUS_RATE as i32,
                    ch,
                    1,
                    ch.saturating_sub(1),
                    mapping,
                )
                .map_err(|e| format!("failed to create shadow decoder: {e:?}"))?;
                (ShadowInner::Multistream(dec), 1usize)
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
            }
            | ChannelMapping::Family255 {
                stream_count,
                coupled_count,
                mapping,
            } => {
                let n = usize::from(*stream_count);
                let c = usize::from(*coupled_count);
                let dec = opus_multistream_decoder_create(OPUS_RATE as i32, ch, n, c, mapping)
                    .map_err(|e| format!("failed to create shadow multistream decoder: {e:?}"))?;
                (ShadowInner::Multistream(dec), n)
            }
            ChannelMapping::Family3 {
                stream_count,
                coupled_count,
                demixing_matrix,
            } => {
                let n = usize::from(*stream_count);
                let c = usize::from(*coupled_count);
                let mut mat_bytes = Vec::with_capacity(demixing_matrix.len() * 2);
                for &cell in demixing_matrix {
                    mat_bytes.extend_from_slice(&cell.to_le_bytes());
                }
                let dec =
                    opus_projection_decoder_create(OPUS_RATE as i32, ch, n, c, &mat_bytes)
                        .map_err(|e| {
                            format!("failed to create shadow projection decoder: {e:?}")
                        })?;
                (ShadowInner::Projection(dec), n)
            }
        };

        Ok(Self {
            inner,
            channels: ch,
            nb_streams,
            scratch: vec![0.0f32; MAX_FRAME_SAMPLES * ch],
        })
    }

    /// Number of elementary Opus streams in this layout.
    pub fn nb_streams(&self) -> usize {
        self.nb_streams
    }

    /// Decodes `packet` (or PLC when `plc == true`) and returns per-stream `OPUS_GET_FINAL_RANGE`.
    pub fn decode_ranges(&mut self, packet: &[u8], plc: bool) -> Result<(usize, Vec<u32>), String> {
        let nb_samples = opus_packet_get_nb_samples(packet, packet.len(), OPUS_RATE)
            .map_err(|e| format!("invalid Opus packet for range tracking: {e:?}"))?;
        let needed = nb_samples * self.channels;
        if self.scratch.len() < needed {
            self.scratch.resize(needed, 0.0);
        }

        let decode_slice = if plc { &[][..] } else { packet };
        match &mut self.inner {
            ShadowInner::Multistream(dec) => {
                opus_multistream_decode_float(
                    dec,
                    decode_slice,
                    decode_slice.len(),
                    &mut self.scratch,
                    nb_samples,
                    false,
                )
                .map_err(|e| format!("shadow multistream decode failed: {e:?}"))?;
            }
            ShadowInner::Projection(dec) => {
                opus_projection_decode_float(
                    dec,
                    decode_slice,
                    decode_slice.len(),
                    &mut self.scratch,
                    nb_samples,
                    false,
                )
                .map_err(|e| format!("shadow projection decode failed: {e:?}"))?;
            }
        }

        let mut rngs = Vec::with_capacity(self.nb_streams);
        let ms_dec = match &mut self.inner {
            ShadowInner::Multistream(dec) => dec,
            ShadowInner::Projection(dec) => dec.multistream_decoder(),
        };
        for s in 0..self.nb_streams {
            let st = ms_dec
                .decoder_state(s)
                .ok_or_else(|| format!("missing elementary decoder stream {s}"))?;
            let mut rng = 0u32;
            opus_decoder_ctl(st, OpusDecoderCtlRequest::GetFinalRange(&mut rng))
                .map_err(|e| format!("OPUS_GET_FINAL_RANGE failed on stream {s}: {e:?}"))?;
            rngs.push(rng);
        }

        Ok((nb_samples, rngs))
    }
}

/// Sequential Ogg Opus demuxer that writes `--save-range` lines for every audio packet
/// across single-link and chained Ogg Opus streams.
pub struct OggRangeTracker<W: Write> {
    diag: RangeDiagWriter<W>,
    sync: OggSyncState,
    active_serial: Option<u32>,
    stream: Option<OggStreamState>,
    decoder: Option<ShadowRangeDecoder>,
    seen_tags: bool,
    packet_loss_perc: u8,
    plc_rng: u64,
    error: Option<String>,
}

impl<W: Write> OggRangeTracker<W> {
    /// Creates a new tracker writing diagnostic lines to `writer` with 0% simulated packet loss.
    pub fn new(writer: W) -> Result<Self, String> {
        Self::with_packet_loss(writer, 0, DEFAULT_PLC_SEED)
    }

    /// Creates a new tracker synchronized with `OggOpusFile`'s simulated packet loss PRNG.
    pub fn with_packet_loss(
        writer: W,
        packet_loss_perc: u8,
        plc_seed: u64,
    ) -> Result<Self, String> {
        let diag = RangeDiagWriter::new(writer).map_err(|e| format!("range writer error: {e}"))?;
        Ok(Self {
            diag,
            sync: OggSyncState::new(),
            active_serial: None,
            stream: None,
            decoder: None,
            seen_tags: false,
            packet_loss_perc: packet_loss_perc.min(100),
            plc_rng: if plc_seed == 0 { 1 } else { plc_seed },
            error: None,
        })
    }

    /// Feeds raw Ogg stream bytes sequentially into the tracker.
    pub fn feed(&mut self, bytes: &[u8]) {
        if self.error.is_some() || bytes.is_empty() {
            return;
        }
        self.sync.write(bytes);
        self.drain_pages(false);
    }

    /// Flushes any final page at EOF and flushes the underlying `RangeDiagWriter`.
    pub fn finish(&mut self) -> Result<(), String> {
        self.drain_pages(true);
        if let Some(err) = self.error.take() {
            return Err(err);
        }
        self.diag
            .flush()
            .map_err(|e| format!("failed to flush range file: {e}"))
    }

    fn drain_pages(&mut self, eof: bool) {
        loop {
            if self.error.is_some() {
                return;
            }
            let (page_opt, _) = if eof {
                self.sync.page_out_with_skipped_eof()
            } else {
                self.sync.page_out_with_skipped()
            };
            let Some(page) = page_opt else {
                break;
            };

            if page.is_bos() {
                let serial = page.bitstream_serial_number;
                let mut tmp_stream = OggStreamState::new(serial);
                if tmp_stream.page_in(&page).is_err() {
                    continue;
                }
                if let Ok(Some(pkt)) = tmp_stream.packet_out() {
                    if pkt.data.len() >= OPUS_HEAD_MAGIC.len() && pkt.data[..8] == OPUS_HEAD_MAGIC {
                        match OpusHead::parse(&pkt.data) {
                            Ok(head) => match ShadowRangeDecoder::from_head(&head) {
                                Ok(dec) => {
                                    self.active_serial = Some(serial);
                                    self.stream = Some(tmp_stream);
                                    self.decoder = Some(dec);
                                    self.seen_tags = false;
                                }
                                Err(e) => {
                                    self.error = Some(e);
                                    return;
                                }
                            },
                            Err(OggOpusError::Unimplemented) => {
                                // Ignore non-decodable links; main decoder reports error.
                                self.active_serial = None;
                                self.stream = None;
                                self.decoder = None;
                            }
                            Err(_) => {}
                        }
                    }
                }
                continue;
            }

            let Some(serial) = self.active_serial else {
                continue;
            };
            if page.bitstream_serial_number != serial {
                continue;
            }

            let Some(stream) = &mut self.stream else {
                continue;
            };
            if stream.page_in_with_diagnostics(&page).is_err() {
                continue;
            }

            loop {
                match stream.packet_out() {
                    Ok(Some(pkt)) => {
                        if !self.seen_tags {
                            self.seen_tags = true;
                            continue;
                        }
                        if pkt.data.is_empty() {
                            continue;
                        }
                        let Some(dec) = &mut self.decoder else {
                            continue;
                        };
                        let lost = self.packet_loss_perc > 0
                            && (xorshift64(&mut self.plc_rng) % 100)
                                < u64::from(self.packet_loss_perc);
                        match dec.decode_ranges(&pkt.data, lost) {
                            Ok((nb_samples, rngs)) => {
                                if let Err(e) = self.diag.save_range(nb_samples, &pkt.data, &rngs) {
                                    self.error = Some(format!("failed to write range line: {e}"));
                                    return;
                                }
                            }
                            Err(_) => {
                                // Tolerate corrupted/unparseable packets on holes without panicking.
                            }
                        }
                    }
                    Ok(None) => break,
                    Err(_) => {
                        // Ogg discontinuity (hole): continue extracting subsequent packets.
                    }
                }
            }

            if page.is_eos() {
                self.active_serial = None;
                self.stream = None;
                self.decoder = None;
                self.seen_tags = false;
            }
        }
    }
}

/// Runs an [`OggRangeTracker`] over a sequential `Read` source from start to EOF (0% loss).
pub fn write_ranges_from_reader<R: Read, W: Write>(reader: R, writer: W) -> Result<(), String> {
    write_ranges_from_reader_with_loss(reader, writer, 0, DEFAULT_PLC_SEED)
}

/// Runs an [`OggRangeTracker`] over a sequential `Read` source with synchronized simulated PLC.
pub fn write_ranges_from_reader_with_loss<R: Read, W: Write>(
    mut reader: R,
    writer: W,
    packet_loss_perc: u8,
    plc_seed: u64,
) -> Result<(), String> {
    let mut tracker = OggRangeTracker::with_packet_loss(writer, packet_loss_perc, plc_seed)?;
    let mut buf = [0u8; 8192];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("failed reading input for --save-range: {e}"))?;
        if n == 0 {
            break;
        }
        tracker.feed(&buf[..n]);
    }
    tracker.finish()
}

/// Adapter that tees every byte read from `inner` into an [`OggRangeTracker`] (for unseekable inputs).
pub struct RangeTeeReader<R, W: Write> {
    inner: R,
    tracker: OggRangeTracker<W>,
}

impl<R, W: Write> RangeTeeReader<R, W> {
    /// Creates a new tee reader wrapping `inner` and writing diagnostics to `writer` (0% loss).
    pub fn new(inner: R, writer: W) -> Result<Self, String> {
        Self::with_packet_loss(inner, writer, 0, DEFAULT_PLC_SEED)
    }

    /// Creates a new tee reader synchronized with simulated packet loss parameters.
    pub fn with_packet_loss(
        inner: R,
        writer: W,
        packet_loss_perc: u8,
        plc_seed: u64,
    ) -> Result<Self, String> {
        Ok(Self {
            inner,
            tracker: OggRangeTracker::with_packet_loss(writer, packet_loss_perc, plc_seed)?,
        })
    }

    /// Finishes the range tracker and flushes its output.
    pub fn finish_range(&mut self) -> Result<(), String> {
        self.tracker.finish()
    }
}

impl<R: Read, W: Write> Read for RangeTeeReader<R, W> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.tracker.feed(&buf[..n]);
        }
        Ok(n)
    }
}
