//! RFC 3533 `OggStreamState` (logical bitstream muxer/demuxer), `OggPageDiagnostics`,
//! and `OggMuxTracker` (chained & multiplexed stream BOS/EOS ordering validator).

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::mem;

use crate::lacing::encode_lacing;
use crate::page::{sum_segment_table_range, OggPacket, OggPage};
use crate::{FLAG_BOS, FLAG_CONTINUED, FLAG_EOS, MAX_BODY_SIZE, OggError};

/// Soft RFC 3533 conformance diagnostics observed during `OggStreamState::page_in_with_diagnostics`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OggPageDiagnostics {
    /// A non-BOS page arrived before any BOS page was seen for this logical stream.
    pub missing_bos: bool,
    /// A BOS page arrived after a BOS page was already seen for this logical stream.
    pub duplicate_bos: bool,
    /// A page arrived after an EOS page was already seen for this logical stream.
    pub page_after_eos: bool,
    /// Sequence number discontinuity: `Some((expected_seq, actual_seq))`.
    pub sequence_gap: Option<(u32, u32)>,
    /// A page with zero completed packets carried a granule position other than `-1`.
    pub nonzero_granule_without_packet: bool,
    /// `FLAG_CONTINUED` was set without an active unfinished packet (or immediately after a gap).
    pub unexpected_continuation: bool,
    /// `FLAG_CONTINUED` was clear while an unfinished packet was pending with no sequence gap.
    pub missing_continuation: bool,
}

impl OggPageDiagnostics {
    /// Returns `true` if any RFC 3533 diagnostic warning was triggered on this page.
    pub const fn has_warnings(&self) -> bool {
        self.missing_bos
            || self.duplicate_bos
            || self.page_after_eos
            || self.sequence_gap.is_some()
            || self.nonzero_granule_without_packet
            || self.unexpected_continuation
            || self.missing_continuation
    }
}

/// Logical Ogg bitstream state supporting both demuxing (`page_in`/`packet_out`) and
/// muxing (`packet_in`/`page_out`/`flush`).
///
/// Supports all 32-bit serial numbers including edge values `0x0000_0000` and `0xFFFF_FFFF`.
#[derive(Debug)]
pub struct OggStreamState {
    serial_no: u32,

    // Demuxer state
    has_bos: bool,
    has_eos: bool,
    last_page_seq: Option<u32>,
    pending_packet: Vec<u8>,
    pending_packet_is_bos: bool,
    in_continued_packet: bool,
    packet_queue: VecDeque<OggPacket>,
    next_demux_packet_no: i64,
    pending_discontinuity: bool,

    // Muxer state
    mux_bos_emitted: bool,
    mux_eos_emitted: bool,
    mux_page_seq: u32,
    mux_segs: Vec<u8>,
    mux_body: Vec<u8>,
    mux_granule: i64,
    mux_has_completed: bool,
    mux_page_is_cont: bool,
    mux_page_has_eos: bool,
    mux_ready_pages: VecDeque<OggPage>,
}

impl OggStreamState {
    /// Create a new logical stream state bound to `serial_no`.
    pub const fn new(serial_no: u32) -> Self {
        Self {
            serial_no,
            has_bos: false,
            has_eos: false,
            last_page_seq: None,
            pending_packet: Vec::new(),
            pending_packet_is_bos: false,
            in_continued_packet: false,
            packet_queue: VecDeque::new(),
            next_demux_packet_no: 0,
            pending_discontinuity: false,
            mux_bos_emitted: false,
            mux_eos_emitted: false,
            mux_page_seq: 0,
            mux_segs: Vec::new(),
            mux_body: Vec::new(),
            mux_granule: -1,
            mux_has_completed: false,
            mux_page_is_cont: false,
            mux_page_has_eos: false,
            mux_ready_pages: VecDeque::new(),
        }
    }

    /// Return the logical bitstream serial number.
    pub const fn serial_no(&self) -> u32 {
        self.serial_no
    }

    /// Return `true` if a BOS page has been ingested by the demuxer or emitted by the muxer.
    pub const fn has_bos(&self) -> bool {
        self.has_bos || self.mux_bos_emitted
    }

    /// Return `true` if an EOS page has been ingested by the demuxer or emitted by the muxer.
    pub const fn has_eos(&self) -> bool {
        self.has_eos || self.mux_eos_emitted
    }

    /// Return the last ingested page sequence number, if any.
    pub const fn last_page_seq(&self) -> Option<u32> {
        self.last_page_seq
    }

    /// Reset all muxer and demuxer buffers while keeping the current serial number.
    pub fn reset(&mut self) {
        let serial = self.serial_no;
        self.reset_with_serial(serial);
    }

    /// Reset all muxer and demuxer buffers and assign a new `serial_no`.
    pub fn reset_with_serial(&mut self, serial_no: u32) {
        self.serial_no = serial_no;
        self.has_bos = false;
        self.has_eos = false;
        self.last_page_seq = None;
        self.pending_packet.clear();
        self.pending_packet_is_bos = false;
        self.in_continued_packet = false;
        self.packet_queue.clear();
        self.next_demux_packet_no = 0;
        self.pending_discontinuity = false;

        self.mux_bos_emitted = false;
        self.mux_eos_emitted = false;
        self.mux_page_seq = 0;
        self.mux_segs.clear();
        self.mux_body.clear();
        self.mux_granule = -1;
        self.mux_has_completed = false;
        self.mux_page_is_cont = false;
        self.mux_page_has_eos = false;
        self.mux_ready_pages.clear();
    }

    /// Submit a parsed Ogg page to the demuxer, returning soft RFC 3533 diagnostics.
    pub fn page_in_with_diagnostics(
        &mut self,
        page: &OggPage,
    ) -> Result<OggPageDiagnostics, OggError> {
        if page.bitstream_serial_number != self.serial_no {
            return Err(OggError::SerialMismatch);
        }
        if page.version != 0u8 {
            return Err(OggError::InvalidVersion(page.version));
        }
        if page.segment_table.len() > 255 || page.body.len() > MAX_BODY_SIZE {
            return Err(OggError::PageTooLarge);
        }
        let seg_sum = sum_segment_table_range(&page.segment_table, 0, page.segment_table.len());
        if seg_sum != page.body.len() {
            return Err(OggError::InvalidLacing);
        }

        let missing_bos = !self.has_bos && !page.is_bos();
        let duplicate_bos = self.has_bos && page.is_bos();
        let page_after_eos = self.has_eos;
        let sequence_gap = match self.last_page_seq {
            Some(prev) => {
                let expected = prev.wrapping_add(1);
                if page.page_sequence_number != expected {
                    Some((expected, page.page_sequence_number))
                } else {
                    None
                }
            }
            None => None,
        };
        let nonzero_granule_without_packet =
            page.completed_packet_count() == 0 && page.granule_position != -1;
        let unexpected_continuation =
            page.is_continued() && (!self.in_continued_packet || sequence_gap.is_some());
        let missing_continuation =
            !page.is_continued() && self.in_continued_packet && sequence_gap.is_none();

        if sequence_gap.is_some() {
            self.pending_packet.clear();
            self.pending_packet_is_bos = false;
            self.in_continued_packet = false;
            self.pending_discontinuity = true;
        }

        let mut skipping_orphan = false;
        if unexpected_continuation {
            self.pending_packet.clear();
            self.pending_packet_is_bos = false;
            self.in_continued_packet = false;
            skipping_orphan = true;
        } else if missing_continuation {
            self.pending_packet.clear();
            self.pending_packet_is_bos = false;
            self.in_continued_packet = false;
        }

        let starting_fresh_bos = page.is_bos() && !self.has_bos;
        let mut body_offset: usize = 0;
        let mut completed_on_page: usize = 0;
        let mut seg_idx: usize = 0;
        while seg_idx < page.segment_table.len() {
            let seg = page.segment_table[seg_idx];
            let seg_len = seg as usize;
            let next_offset = body_offset + seg_len;
            if !skipping_orphan {
                if self.pending_packet.is_empty()
                    && !self.in_continued_packet
                    && starting_fresh_bos
                    && completed_on_page == 0
                {
                    self.pending_packet_is_bos = true;
                }
                if let Some(slice) = page.body.get(body_offset..next_offset) {
                    self.pending_packet.extend_from_slice(slice);
                }
            }
            body_offset = next_offset;

            if seg < 255u8 {
                if skipping_orphan {
                    skipping_orphan = false;
                    self.pending_packet.clear();
                    self.pending_packet_is_bos = false;
                } else {
                    let data = mem::take(&mut self.pending_packet);
                    let bos = self.pending_packet_is_bos;
                    self.pending_packet_is_bos = false;
                    self.in_continued_packet = false;
                    let pkt_no = self.next_demux_packet_no;
                    self.next_demux_packet_no = self.next_demux_packet_no.wrapping_add(1);
                    self.packet_queue.push_back(OggPacket {
                        data,
                        bos,
                        eos: false,
                        granule_position: -1,
                        packet_no: pkt_no,
                    });
                    completed_on_page += 1;
                }
            }
            seg_idx += 1;
        }

        if completed_on_page > 0 {
            if let Some(last_pkt) = self.packet_queue.back_mut() {
                last_pkt.granule_position = page.granule_position;
                if page.is_eos() {
                    last_pkt.eos = true;
                }
            }
        }

        if !skipping_orphan && page.ends_with_unfinished_packet() {
            self.in_continued_packet = true;
        } else {
            self.in_continued_packet = false;
            self.pending_packet.clear();
            self.pending_packet_is_bos = false;
        }

        if page.is_bos() {
            self.has_bos = true;
        }
        if page.is_eos() {
            self.has_eos = true;
        }
        self.last_page_seq = Some(page.page_sequence_number);

        Ok(OggPageDiagnostics {
            missing_bos,
            duplicate_bos,
            page_after_eos,
            sequence_gap,
            nonzero_granule_without_packet,
            unexpected_continuation,
            missing_continuation,
        })
    }

    /// Submit a parsed Ogg page to the demuxer.
    pub fn page_in(&mut self, page: &OggPage) -> Result<(), OggError> {
        self.page_in_with_diagnostics(page).map(|_| ())
    }

    /// Pop the next reassembled packet from the demuxer.
    ///
    /// Returns `Err(OggError::Discontinuity)` once after a page sequence gap before resuming
    /// with subsequent valid packets (matching `libogg` `-1` hole signaling).
    pub fn packet_out(&mut self) -> Result<Option<OggPacket>, OggError> {
        if self.pending_discontinuity {
            self.pending_discontinuity = false;
            return Err(OggError::Discontinuity);
        }
        Ok(self.packet_queue.pop_front())
    }

    /// Submit a packet to the muxer, splitting across multiple Ogg pages if needed.
    pub fn packet_in(&mut self, packet: &OggPacket) -> Result<(), OggError> {
        if self.mux_eos_emitted || self.mux_page_has_eos {
            return Err(OggError::Discontinuity);
        }
        let segs = encode_lacing(packet.data.len());
        let total_segs = segs.len();
        let mut seg_pos: usize = 0;
        let mut data_pos: usize = 0;

        while seg_pos < total_segs {
            if self.mux_segs.len() >= 255 {
                self.emit_mux_page();
                if seg_pos > 0 {
                    self.mux_page_is_cont = true;
                }
            }
            let avail = 255 - self.mux_segs.len();
            let rem_segs = total_segs - seg_pos;
            let take = if avail < rem_segs { avail } else { rem_segs };
            let end_seg = seg_pos + take;
            let mut chunk_bytes: usize = 0;
            while seg_pos < end_seg && seg_pos < segs.len() {
                let s = segs[seg_pos];
                self.mux_segs.push(s);
                chunk_bytes += s as usize;
                seg_pos += 1;
            }
            let next_data_pos = data_pos + chunk_bytes;
            if let Some(chunk) = packet.data.get(data_pos..next_data_pos) {
                self.mux_body.extend_from_slice(chunk);
            }
            data_pos = next_data_pos;

            if seg_pos < total_segs {
                self.emit_mux_page();
                self.mux_page_is_cont = true;
            } else {
                self.mux_granule = packet.granule_position;
                self.mux_has_completed = true;
                if packet.eos {
                    self.mux_page_has_eos = true;
                }
                if !self.mux_bos_emitted || self.mux_page_has_eos || self.mux_segs.len() >= 255 {
                    self.emit_mux_page();
                }
            }
        }
        Ok(())
    }

    /// Emit the next complete muxed Ogg page when buffered data reaches the flush threshold
    /// (BOS, EOS, 255 segments, or `>= 4096` body bytes).
    pub fn page_out(&mut self) -> Result<Option<OggPage>, OggError> {
        if let Some(page) = self.mux_ready_pages.pop_front() {
            return Ok(Some(page));
        }
        if !self.mux_segs.is_empty()
            && (!self.mux_bos_emitted
                || self.mux_page_has_eos
                || self.mux_body.len() >= 4096
                || self.mux_segs.len() >= 255)
        {
            self.emit_mux_page();
            return Ok(self.mux_ready_pages.pop_front());
        }
        Ok(None)
    }

    /// Force-flush any buffered muxed packet data into an Ogg page regardless of size.
    pub fn flush(&mut self) -> Result<Option<OggPage>, OggError> {
        if let Some(page) = self.mux_ready_pages.pop_front() {
            return Ok(Some(page));
        }
        if !self.mux_segs.is_empty() {
            self.emit_mux_page();
            return Ok(self.mux_ready_pages.pop_front());
        }
        Ok(None)
    }

    /// Flush any pending data with `FLAG_EOS`, or emit an empty 0-segment EOS page if needed.
    pub fn flush_eos(&mut self, granule: i64) -> Result<Option<OggPage>, OggError> {
        if let Some(page) = self.mux_ready_pages.pop_front() {
            return Ok(Some(page));
        }
        if !self.mux_segs.is_empty() {
            self.mux_page_has_eos = true;
            self.emit_mux_page();
            return Ok(self.mux_ready_pages.pop_front());
        }
        if !self.mux_eos_emitted {
            let mut flags = FLAG_EOS;
            if !self.mux_bos_emitted {
                flags |= FLAG_BOS;
            }
            let mut page = OggPage {
                version: 0,
                header_type: flags,
                granule_position: granule,
                bitstream_serial_number: self.serial_no,
                page_sequence_number: self.mux_page_seq,
                checksum: 0,
                segment_table: Vec::new(),
                body: Vec::new(),
            };
            page.checksum = page.compute_checksum();
            self.mux_page_seq = self.mux_page_seq.wrapping_add(1);
            self.mux_bos_emitted = true;
            self.mux_eos_emitted = true;
            return Ok(Some(page));
        }
        Ok(None)
    }

    fn emit_mux_page(&mut self) {
        let mut flags: u8 = 0;
        if self.mux_page_is_cont {
            flags |= FLAG_CONTINUED;
        }
        if !self.mux_bos_emitted {
            flags |= FLAG_BOS;
        }
        if self.mux_page_has_eos {
            flags |= FLAG_EOS;
        }
        let granule = if self.mux_has_completed {
            self.mux_granule
        } else {
            -1
        };
        let segment_table = mem::take(&mut self.mux_segs);
        let body = mem::take(&mut self.mux_body);
        let mut page = OggPage {
            version: 0,
            header_type: flags,
            granule_position: granule,
            bitstream_serial_number: self.serial_no,
            page_sequence_number: self.mux_page_seq,
            checksum: 0,
            segment_table,
            body,
        };
        if page.segment_table.len() <= 255 {
            page.checksum = page.compute_checksum();
        }
        self.mux_page_seq = self.mux_page_seq.wrapping_add(1);
        self.mux_bos_emitted = true;
        if self.mux_page_has_eos {
            self.mux_eos_emitted = true;
        }
        self.mux_granule = -1;
        self.mux_has_completed = false;
        self.mux_page_is_cont = false;
        self.mux_page_has_eos = false;
        self.mux_ready_pages.push_back(page);
    }
}

/// Result of observing a page in `OggMuxTracker`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OggMuxObservation {
    /// `true` when this BOS page begins a new physical chain link (no previously active streams).
    pub new_chain_link: bool,
    /// `true` when a BOS page appeared after a non-BOS page while another stream is still active.
    pub muxing_violation: bool,
    /// `true` when this BOS page reuses the serial number of an already-active logical stream.
    pub duplicate_serial_in_group: bool,
}

/// Tracks active logical streams across chained and multiplexed physical Ogg bitstreams
/// to enforce RFC 3533 §4 BOS/EOS grouping rules.
#[derive(Debug, Clone, Default)]
pub struct OggMuxTracker {
    active_serials: Vec<u32>,
    seen_non_bos_in_group: bool,
}

impl OggMuxTracker {
    /// Create a new empty mux/chain tracker.
    pub const fn new() -> Self {
        Self {
            active_serials: Vec::new(),
            seen_non_bos_in_group: false,
        }
    }

    /// Observe the next physical Ogg page and report chain/multiplexing state transitions.
    pub fn observe_page(&mut self, page: &OggPage) -> OggMuxObservation {
        let mut obs = OggMuxObservation::default();
        let serial = page.bitstream_serial_number;
        if page.is_bos() {
            if self.active_serials.is_empty() {
                obs.new_chain_link = true;
                self.seen_non_bos_in_group = false;
            } else if self.seen_non_bos_in_group {
                obs.muxing_violation = true;
            }
            if self.active_serials.contains(&serial) {
                obs.duplicate_serial_in_group = true;
            } else if !page.is_eos() {
                self.active_serials.push(serial);
            }
        } else {
            self.seen_non_bos_in_group = true;
            if page.is_eos() {
                self.active_serials.retain(|&s| s != serial);
            }
        }
        obs
    }

    /// Number of currently active (BOS seen, EOS not yet seen) logical streams.
    pub fn active_stream_count(&self) -> usize {
        self.active_serials.len()
    }

    /// Returns `true` if at least one logical stream is still open (awaiting EOS).
    pub fn has_active_streams(&self) -> bool {
        !self.active_serials.is_empty()
    }

    /// Reset all tracked streams.
    pub fn reset(&mut self) {
        self.active_serials.clear();
        self.seen_non_bos_in_group = false;
    }
}
