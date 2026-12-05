//! PCAP -> Ogg Opus extraction pipeline with dynamic PT auto-lock, RFC 6716 Opus packet
//! validation, RFC 1982 modular sequence filtering, and RFC 7845 Ogg Opus muxing.

use std::io::{Read, Write};

use ogg_core::{OggPacket, OggStreamState};
use ogg_opus::{ChannelMapping, OggOpusError, OpusHead, OpusTags};
use opus_rs::OpusError;

use crate::pcap::PcapReader;
use crate::rtp::{is_dynamic_payload_type, parse_rtp, seq_is_newer, RTP_MAX_PAYLOAD_TYPE};
use crate::transport::random_ogg_serial;
use crate::RtpError;

/// Default RFC 7845 `OpusHead.pre_skip` used during PCAP extraction (6.5 ms at 48 kHz).
///
/// Satisfies `opusinfo`'s `pre_skip >= 120` requirement while keeping short captures valid.
pub const DEFAULT_EXTRACT_PRE_SKIP: u16 = 312;
/// Minimum `pre_skip` accepted by `opusinfo` without low-preskip warnings.
pub const MIN_EXTRACT_PRE_SKIP: u16 = 120;
/// Maximum audio samples accumulated per Ogg page before forcing a flush (1.0 s at 48 kHz),
/// preventing `opusinfo`'s 5.0 s high-muxing-delay warning on streams of tiny packets.
pub const MAX_PAGE_SAMPLES_48K: u64 = 48_000;

/// Validates an RFC 6716 Opus packet's TOC, framing, and padding and returns its exact
/// 48 kHz duration in samples (`120..=5760`).
pub fn opus_packet_samples_48k(payload: &[u8]) -> Result<u32, RtpError> {
    if payload.is_empty() {
        return Err(RtpError::Opus(OpusError::InvalidPacket));
    }
    let _parsed = opus_rs::opus_packet_parse(payload, payload.len()).map_err(OpusError::from)?;
    let samples = opus_rs::opus_packet_get_nb_samples(payload, payload.len(), 48_000)
        .map_err(OpusError::from)?;
    if samples == 0 {
        return Err(RtpError::Opus(OpusError::InvalidPacket));
    }
    u32::try_from(samples).map_err(|_| RtpError::Opus(OpusError::InvalidPacket))
}

/// Configuration for [`extract_pcap_to_ogg_opus`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PcapExtractConfig {
    /// Optional UDP destination port filter (`None` auto-locks onto the first valid Opus stream).
    pub port: Option<u16>,
    /// Optional 7-bit RTP payload type filter (`None` auto-locks onto dynamic PTs `96..=127`).
    pub payload_type: Option<u8>,
    /// Original input sample rate recorded in `OpusHead` (default: `48000`).
    pub sample_rate: u32,
    /// Channel count recorded in `OpusHead` (1 or 2; default: `2`).
    pub channels: u8,
    /// Optional explicit `OpusHead.pre_skip` (`None` auto-selects `312`, clamped to `total_samples`
    /// if `120 <= total_samples < 312`).
    pub pre_skip: Option<u16>,
    /// Vendor string written into `OpusTags`.
    pub vendor: String,
    /// Optional explicit Ogg logical bitstream serial number (`None` picks a random non-edge serial).
    pub serial_no: Option<u32>,
}

impl Default for PcapExtractConfig {
    fn default() -> Self {
        Self {
            port: None,
            payload_type: None,
            sample_rate: 48_000,
            channels: 2,
            pre_skip: None,
            vendor: String::from("opus-rs opusrtp"),
            serial_no: None,
        }
    }
}

/// Summary statistics returned by [`extract_pcap_to_ogg_opus`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PcapExtractStats {
    pub packets_written: usize,
    pub packets_dropped_ooo: usize,
    pub packets_skipped: usize,
    pub total_samples_48k: u64,
    pub locked_port: Option<u16>,
    pub locked_payload_type: Option<u8>,
    pub locked_ssrc: Option<u32>,
}

fn write_flushed_pages<W: Write>(
    stream: &mut OggStreamState,
    writer: &mut W,
) -> Result<(), RtpError> {
    while let Some(page) = stream.flush()? {
        let bytes = page.serialize()?;
        writer.write_all(&bytes)?;
    }
    Ok(())
}

fn write_ready_pages<W: Write>(
    stream: &mut OggStreamState,
    writer: &mut W,
) -> Result<bool, RtpError> {
    let mut emitted = false;
    while let Some(page) = stream.page_out()? {
        let bytes = page.serialize()?;
        writer.write_all(&bytes)?;
        emitted = true;
    }
    Ok(emitted)
}

fn emit_ogg_headers<W: Write>(
    stream: &mut OggStreamState,
    writer: &mut W,
    config: &PcapExtractConfig,
    pre_skip: u16,
    no_audio_packets: bool,
) -> Result<(), RtpError> {
    let head = OpusHead {
        version: 1,
        channels: config.channels,
        pre_skip,
        input_sample_rate: config.sample_rate,
        output_gain: 0,
        mapping_family: 0,
        mapping: ChannelMapping::Family0,
    };
    let head_bytes = head.serialize()?;
    stream.packet_in(&OggPacket {
        data: head_bytes,
        bos: true,
        eos: false,
        granule_position: 0,
        packet_no: 0,
    })?;
    write_flushed_pages(stream, writer)?;

    let tags = OpusTags::new(config.vendor.clone());
    let tags_bytes = tags.serialize(0)?;
    stream.packet_in(&OggPacket {
        data: tags_bytes,
        bos: false,
        eos: no_audio_packets,
        granule_position: 0,
        packet_no: 1,
    })?;
    write_flushed_pages(stream, writer)?;

    Ok(())
}

/// Extracts an RFC 7587 Opus RTP stream from a `.pcap` capture and writes a strict RFC 7845
/// Ogg Opus stream to `writer`.
pub fn extract_pcap_to_ogg_opus<R: Read, W: Write>(
    reader: R,
    mut writer: W,
    config: &PcapExtractConfig,
) -> Result<PcapExtractStats, RtpError> {
    if config.channels == 0 || config.channels > 2 {
        return Err(RtpError::OggOpus(OggOpusError::InvalidArgument));
    }
    if let Some(pt) = config.payload_type {
        if pt > RTP_MAX_PAYLOAD_TYPE {
            return Err(RtpError::InvalidPayloadType(pt));
        }
    }
    if let Some(p) = config.port {
        if p == 0 {
            return Err(RtpError::OggOpus(OggOpusError::InvalidArgument));
        }
    }

    let mut pcap = PcapReader::open(reader)?;
    let _link = pcap.link_type()?;

    let serial = config.serial_no.unwrap_or_else(random_ogg_serial);
    let mut stream = OggStreamState::new(serial);

    let mut locked_port = config.port;
    let mut locked_pt = config.payload_type;
    let mut locked_ssrc: Option<u32> = None;
    let mut last_seq: Option<u16> = None;

    let mut stats = PcapExtractStats::default();
    let mut headers_written = false;
    let mut initial_buf: Vec<(Vec<u8>, u32)> = Vec::new();
    let mut initial_samples: u64 = 0;

    let mut pending: Option<(Vec<u8>, u32)> = None;
    let mut granule: i64 = 0;
    let mut page_samples: u64 = 0;
    let mut packet_no: i64 = 2;

    while let Some((_src_port, dst_port, udp_payload)) = pcap.next_udp_payload()? {
        if let Some(want_port) = locked_port {
            if dst_port != want_port {
                stats.packets_skipped += 1;
                continue;
            }
        }

        let rtp = match parse_rtp(&udp_payload) {
            Ok(pkt) => pkt,
            Err(_) => {
                stats.packets_skipped += 1;
                continue;
            }
        };

        if let Some(want_pt) = locked_pt {
            if rtp.header.payload_type != want_pt {
                stats.packets_skipped += 1;
                continue;
            }
        } else if !is_dynamic_payload_type(rtp.header.payload_type) {
            stats.packets_skipped += 1;
            continue;
        }

        if let Some(want_ssrc) = locked_ssrc {
            if rtp.header.ssrc != want_ssrc {
                stats.packets_skipped += 1;
                continue;
            }
        }

        let samples_48k = match opus_packet_samples_48k(&rtp.payload) {
            Ok(s) => s,
            Err(_) => {
                stats.packets_skipped += 1;
                continue;
            }
        };

        if let Some(prev_seq) = last_seq {
            if !seq_is_newer(rtp.header.sequence_number, prev_seq) {
                stats.packets_dropped_ooo += 1;
                continue;
            }
        } else {
            locked_port = Some(dst_port);
            locked_pt = Some(rtp.header.payload_type);
            locked_ssrc = Some(rtp.header.ssrc);
        }
        last_seq = Some(rtp.header.sequence_number);

        stats.packets_written += 1;
        stats.total_samples_48k += u64::from(samples_48k);

        if !headers_written {
            if let Some(explicit_pre_skip) = config.pre_skip {
                emit_ogg_headers(&mut stream, &mut writer, config, explicit_pre_skip, false)?;
                headers_written = true;
                pending = Some((rtp.payload, samples_48k));
            } else {
                initial_samples += u64::from(samples_48k);
                initial_buf.push((rtp.payload, samples_48k));
                if initial_samples >= u64::from(DEFAULT_EXTRACT_PRE_SKIP) {
                    emit_ogg_headers(
                        &mut stream,
                        &mut writer,
                        config,
                        DEFAULT_EXTRACT_PRE_SKIP,
                        false,
                    )?;
                    headers_written = true;
                    for (data, dur) in initial_buf.drain(..) {
                        if let Some((prev_data, prev_dur)) = pending.replace((data, dur)) {
                            granule += i64::from(prev_dur);
                            page_samples += u64::from(prev_dur);
                            stream.packet_in(&OggPacket {
                                data: prev_data,
                                bos: false,
                                eos: false,
                                granule_position: granule,
                                packet_no,
                            })?;
                            packet_no += 1;
                            if write_ready_pages(&mut stream, &mut writer)? {
                                page_samples = 0;
                            }
                            if page_samples >= MAX_PAGE_SAMPLES_48K {
                                write_flushed_pages(&mut stream, &mut writer)?;
                                page_samples = 0;
                            }
                        }
                    }
                }
            }
        } else if let Some((prev_data, prev_dur)) = pending.replace((rtp.payload, samples_48k)) {
            granule += i64::from(prev_dur);
            page_samples += u64::from(prev_dur);
            stream.packet_in(&OggPacket {
                data: prev_data,
                bos: false,
                eos: false,
                granule_position: granule,
                packet_no,
            })?;
            packet_no += 1;
            if write_ready_pages(&mut stream, &mut writer)? {
                page_samples = 0;
            }
            if page_samples >= MAX_PAGE_SAMPLES_48K {
                write_flushed_pages(&mut stream, &mut writer)?;
                page_samples = 0;
            }
        }
    }

    if !headers_written {
        if initial_buf.is_empty() {
            let pre_skip = config.pre_skip.unwrap_or(DEFAULT_EXTRACT_PRE_SKIP);
            emit_ogg_headers(&mut stream, &mut writer, config, pre_skip, true)?;
        } else {
            let auto_pre_skip = if initial_samples >= u64::from(DEFAULT_EXTRACT_PRE_SKIP) {
                DEFAULT_EXTRACT_PRE_SKIP
            } else if initial_samples >= u64::from(MIN_EXTRACT_PRE_SKIP) {
                initial_samples as u16
            } else {
                DEFAULT_EXTRACT_PRE_SKIP
            };
            let pre_skip = config.pre_skip.unwrap_or(auto_pre_skip);
            emit_ogg_headers(&mut stream, &mut writer, config, pre_skip, false)?;
            for (data, dur) in initial_buf.drain(..) {
                if let Some((prev_data, prev_dur)) = pending.replace((data, dur)) {
                    granule += i64::from(prev_dur);
                    page_samples += u64::from(prev_dur);
                    stream.packet_in(&OggPacket {
                        data: prev_data,
                        bos: false,
                        eos: false,
                        granule_position: granule,
                        packet_no,
                    })?;
                    packet_no += 1;
                    if write_ready_pages(&mut stream, &mut writer)? {
                        page_samples = 0;
                    }
                    if page_samples >= MAX_PAGE_SAMPLES_48K {
                        write_flushed_pages(&mut stream, &mut writer)?;
                        page_samples = 0;
                    }
                }
            }
        }
    }

    if let Some((last_data, last_dur)) = pending {
        granule += i64::from(last_dur);
        stream.packet_in(&OggPacket {
            data: last_data,
            bos: false,
            eos: true,
            granule_position: granule,
            packet_no,
        })?;
        write_flushed_pages(&mut stream, &mut writer)?;
    }

    writer.flush()?;

    stats.locked_port = locked_port;
    stats.locked_payload_type = locked_pt;
    stats.locked_ssrc = locked_ssrc;

    Ok(stats)
}
