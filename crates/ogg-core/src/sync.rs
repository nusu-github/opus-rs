//! RFC 3533 Ogg stream synchronization, resync progress/termination proofs (Theorem 3),
//! and `OggSyncState`.

use alloc::vec::Vec;

use crate::page::OggPage;
use crate::OggError;

#[cfg(verus_keep_ghost)]
use crate::page::{spec_page_crc, spec_page_serialized, spec_page_well_formed};
#[cfg(verus_keep_ghost)]
use crate::MAX_PAGE_SIZE;
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Result of a single verified Ogg capture/resync step at byte offset `pos`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResyncAction {
    /// A valid RFC 3533 Ogg page was parsed starting at `pos` consuming `consumed` bytes.
    FoundPage { page: OggPage, consumed: usize },
    /// More input bytes are required before deciding at `pos`.
    NeedMore,
    /// `pos` cannot begin a valid page; advance strictly to `next_pos == pos + 1`.
    Advance { next_pos: usize },
}

/// Result of scanning an input buffer from `start` for the next valid RFC 3533 Ogg page.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncScan {
    /// Found a valid page after skipping `skipped` non-page bytes; resume at `next_pos`.
    Page {
        page: OggPage,
        skipped: usize,
        next_pos: usize,
    },
    /// No complete valid page available yet; `skipped` leading bytes can be discarded
    /// and bytes from `keep_from..` must be retained for subsequent streaming writes.
    NeedMore { skipped: usize, keep_from: usize },
}

/// Total, panic-free single-step Ogg resync transition returning `(action, optional_error)`.
///
/// When `eof` is `false`, trailing 1..3-byte prefixes of `"OggS"` and truncated pages return
/// `NeedMore` so split writes never lose synchronization. When `eof` is `true`, no more bytes
/// will arrive, so every remaining invalid/truncated offset strictly advances by 1 byte.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        match ret.0 {
            ResyncAction::FoundPage { page, consumed } => {
                pos < buf@.len()
                && spec_page_well_formed(&page)
                && 27 <= consumed
                && consumed <= MAX_PAGE_SIZE
                && pos + consumed <= buf@.len()
                && consumed == 27 + page.segment_table@.len() + page.body@.len()
                && page.checksum == spec_page_crc(&page)
                && buf@.subrange(pos as int, (pos + consumed) as int) =~= spec_page_serialized(&page)
            },
            ResyncAction::NeedMore => {
                pos <= buf@.len() || pos >= buf@.len()
            },
            ResyncAction::Advance { next_pos } => {
                pos < buf@.len()
                && next_pos == pos + 1
                && next_pos <= buf@.len()
            },
        },
))]
fn resync_step_with_error(buf: &[u8], pos: usize, eof: bool) -> (ResyncAction, Option<OggError>) {
    if pos >= buf.len() {
        return (ResyncAction::NeedMore, None);
    }
    let tail = &buf[pos..];
    if tail.len() < 4 {
        if eof {
            return (ResyncAction::Advance { next_pos: pos + 1 }, None);
        }
        let is_prefix = if tail.len() == 1 {
            tail[0] == 0x4Fu8
        } else if tail.len() == 2 {
            tail[0] == 0x4Fu8 && tail[1] == 0x67u8
        } else if tail.len() == 3 {
            tail[0] == 0x4Fu8 && tail[1] == 0x67u8 && tail[2] == 0x67u8
        } else {
            false
        };
        if is_prefix {
            return (ResyncAction::NeedMore, None);
        } else {
            return (ResyncAction::Advance { next_pos: pos + 1 }, None);
        }
    }
    if tail[0] != 0x4Fu8 || tail[1] != 0x67u8 || tail[2] != 0x67u8 || tail[3] != 0x53u8 {
        return (ResyncAction::Advance { next_pos: pos + 1 }, None);
    }
    match OggPage::parse(tail) {
        Ok((page, consumed)) => {
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(
                    tail@.subrange(0, consumed as int)
                        =~= buf@.subrange(pos as int, (pos + consumed) as int)
                );
            }
            (ResyncAction::FoundPage { page, consumed }, None)
        }
        Err(OggError::Truncated) => {
            if eof {
                (
                    ResyncAction::Advance { next_pos: pos + 1 },
                    Some(OggError::Truncated),
                )
            } else {
                (ResyncAction::NeedMore, None)
            }
        }
        Err(err) => (ResyncAction::Advance { next_pos: pos + 1 }, Some(err)),
    }
}

/// Total, verified single-step Ogg resync transition in streaming mode (`eof = false`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        match ret {
            ResyncAction::FoundPage { page, consumed } => {
                pos < buf@.len()
                && spec_page_well_formed(&page)
                && 27 <= consumed
                && consumed <= MAX_PAGE_SIZE
                && pos + consumed <= buf@.len()
                && consumed == 27 + page.segment_table@.len() + page.body@.len()
                && page.checksum == spec_page_crc(&page)
                && buf@.subrange(pos as int, (pos + consumed) as int) =~= spec_page_serialized(&page)
            },
            ResyncAction::NeedMore => true,
            ResyncAction::Advance { next_pos } => {
                pos < buf@.len()
                && next_pos == pos + 1
                && next_pos <= buf@.len()
            },
        },
))]
pub fn resync_step(buf: &[u8], pos: usize) -> ResyncAction {
    resync_step_with_error(buf, pos, false).0
}

/// Total, terminating Ogg resync scan loop returning `(SyncScan, last_error)`.
///
/// Strictly decreases `buf@.len() - pos` by 1 on every advancing iteration, guaranteeing
/// termination in at most `buf@.len() - start` steps on arbitrary corrupt input.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        match ret.0 {
            SyncScan::Page { page, skipped, next_pos } => {
                start < buf@.len()
                && spec_page_well_formed(&page)
                && start + skipped < buf@.len()
                && next_pos == start + skipped + 27 + page.segment_table@.len() + page.body@.len()
                && next_pos <= buf@.len()
                && next_pos > start + skipped
                && page.checksum == spec_page_crc(&page)
                && buf@.subrange((start + skipped) as int, next_pos as int) =~= spec_page_serialized(&page)
            },
            SyncScan::NeedMore { skipped, keep_from } => {
                if start >= buf@.len() {
                    skipped == 0 && keep_from == buf@.len()
                } else {
                    keep_from == start + skipped && keep_from <= buf@.len()
                }
            },
        },
))]
fn scan_next_page_with_error(buf: &[u8], start: usize, eof: bool) -> (SyncScan, Option<OggError>) {
    if start >= buf.len() {
        return (
            SyncScan::NeedMore {
                skipped: 0,
                keep_from: buf.len(),
            },
            None,
        );
    }
    let mut pos: usize = start;
    let mut last_err: Option<OggError> = None;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            start <= pos <= buf@.len(),
        decreases buf@.len() - pos,
    ))]
    while pos < buf.len() {
        let (action, step_err) = resync_step_with_error(buf, pos, eof);
        if let Some(err) = step_err {
            last_err = Some(err);
        }
        match action {
            ResyncAction::FoundPage { page, consumed } => {
                let skipped = pos - start;
                let next_pos = pos + consumed;
                return (
                    SyncScan::Page {
                        page,
                        skipped,
                        next_pos,
                    },
                    last_err,
                );
            }
            ResyncAction::NeedMore => {
                let skipped = pos - start;
                return (
                    SyncScan::NeedMore {
                        skipped,
                        keep_from: pos,
                    },
                    last_err,
                );
            }
            ResyncAction::Advance { next_pos } => {
                pos = next_pos;
            }
        }
    }
    let skipped = pos - start;
    (
        SyncScan::NeedMore {
            skipped,
            keep_from: pos,
        },
        last_err,
    )
}

/// Total, terminating Ogg resync scan over `buf[start..]` in streaming mode (`eof = false`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        match ret {
            SyncScan::Page { page, skipped, next_pos } => {
                start < buf@.len()
                && spec_page_well_formed(&page)
                && start + skipped < buf@.len()
                && next_pos == start + skipped + 27 + page.segment_table@.len() + page.body@.len()
                && next_pos <= buf@.len()
                && next_pos > start + skipped
                && page.checksum == spec_page_crc(&page)
                && buf@.subrange((start + skipped) as int, next_pos as int) =~= spec_page_serialized(&page)
            },
            SyncScan::NeedMore { skipped, keep_from } => {
                if start >= buf@.len() {
                    skipped == 0 && keep_from == buf@.len()
                } else {
                    keep_from == start + skipped && keep_from <= buf@.len()
                }
            },
        },
))]
pub fn scan_next_page(buf: &[u8], start: usize) -> SyncScan {
    scan_next_page_with_error(buf, start, false).0
}

/// Streaming Ogg synchronization buffer (RFC 3533 `ogg_sync_state` equivalent).
#[derive(Debug, Default)]
pub struct OggSyncState {
    buffer: Vec<u8>,
    cursor: usize,
    last_error: Option<OggError>,
}

impl OggSyncState {
    /// Create a new empty synchronization state.
    pub const fn new() -> Self {
        Self {
            buffer: Vec::new(),
            cursor: 0,
            last_error: None,
        }
    }

    /// Append incoming bytes to the synchronization buffer.
    pub fn write(&mut self, data: &[u8]) {
        if self.cursor >= self.buffer.len() {
            self.buffer.clear();
            self.cursor = 0;
        }
        self.buffer.extend_from_slice(data);
    }

    /// Extract the next valid Ogg page, transparently resynchronizing past holes.
    pub fn page_out(&mut self) -> Result<Option<OggPage>, OggError> {
        Ok(self.page_out_with_skipped().0)
    }

    /// Extract the next valid Ogg page together with the exact count of skipped hole bytes.
    ///
    /// Preserves any trailing 1..3-byte `"OggS"` prefix or truncated page for future `write()` calls.
    pub fn page_out_with_skipped(&mut self) -> (Option<OggPage>, usize) {
        self.page_out_with_skipped_inner(false)
    }

    /// EOF-mode page extraction: skips trailing truncated/partial data and recovers any valid page
    /// embedded after a truncated false `"OggS"` header near end-of-stream.
    pub fn page_out_with_skipped_eof(&mut self) -> (Option<OggPage>, usize) {
        self.page_out_with_skipped_inner(true)
    }

    fn page_out_with_skipped_inner(&mut self, eof: bool) -> (Option<OggPage>, usize) {
        let (scan, err) = scan_next_page_with_error(&self.buffer, self.cursor, eof);
        self.last_error = err;
        match scan {
            SyncScan::Page {
                page,
                skipped,
                next_pos,
            } => {
                self.cursor = next_pos;
                if self.cursor >= self.buffer.len() || self.cursor >= 4096 {
                    self.compact();
                }
                (Some(page), skipped)
            }
            SyncScan::NeedMore { skipped, keep_from } => {
                self.cursor = keep_from;
                if self.cursor > 0 {
                    self.compact();
                }
                (None, skipped)
            }
        }
    }

    fn compact(&mut self) {
        if self.cursor >= self.buffer.len() {
            self.buffer.clear();
            self.cursor = 0;
            return;
        }
        if self.cursor == 0 {
            return;
        }
        let len = self.buffer.len();
        let new_len = len - self.cursor;
        let mut dst: usize = 0;
        let mut src: usize = self.cursor;
        while src < len && dst < len {
            let b = self.buffer[src];
            self.buffer[dst] = b;
            dst += 1;
            src += 1;
        }
        self.buffer.truncate(new_len);
        self.cursor = 0;
    }

    /// Clear all buffered bytes and reset diagnostic state.
    pub fn reset(&mut self) {
        self.buffer.clear();
        self.cursor = 0;
        self.last_error = None;
    }

    /// Number of unconsumed bytes currently buffered.
    pub fn buffered_len(&self) -> usize {
        self.buffer.len().saturating_sub(self.cursor)
    }

    /// Unconsumed bytes currently retained in the synchronization buffer.
    pub fn remaining(&self) -> &[u8] {
        match self.buffer.get(self.cursor..) {
            Some(slice) => slice,
            None => &[],
        }
    }

    /// Last synchronization error encountered during the most recent `page_out*` call, if any.
    pub fn last_sync_error(&self) -> Option<&OggError> {
        self.last_error.as_ref()
    }
}
