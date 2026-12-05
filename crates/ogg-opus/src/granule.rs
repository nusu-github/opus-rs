//! RFC 7845 §4 48 kHz granule arithmetic, pre-skip / end-trim gapless windowing,
//! stream diagnostics, and Verus Q1 proofs (Theorem 3).

use crate::OggOpusError;

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// RFC 7845 §4 universal 48 kHz granule clock rate.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OPUS_SAMPLE_RATE: i64 = 48_000;

/// Recommended minimum `pre_skip` (2.5 ms @ 48 kHz); smaller values trigger a warning.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MIN_RECOMMENDED_PRESKIP: u16 = 120;

/// Single-page sample threshold (5.0 s @ 48 kHz) at or above which high muxing delay is flagged.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const HIGH_MUXING_DELAY_SAMPLES: i64 = 240_000;

/// RFC 3533 / RFC 7845 §4 sentinel granule position for pages with zero completed packets.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const GRANULE_UNSET: i64 = -1;

/// Maximum RFC 6716 single Opus packet duration in 48 kHz samples (120 ms).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_PACKET_SAMPLES_48K: i64 = 5_760;

/// Severity level for RFC 7845 §4 stream timing diagnostics.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticSeverity {
    Warning,
    Error,
}

/// Structured RFC 7845 §4 granule and framing diagnostics shared by `OggOpusFile` and `opusinfo`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GranuleDiagnostic {
    /// `OpusHead.pre_skip < 120` (Warning).
    LowPreSkip { pre_skip: u16 },
    /// Single page holds `>= 240_000` samples (5.0 s @ 48 kHz) (Warning).
    HighMuxingDelay { page_samples: i64 },
    /// First audio page is NOT EOS and has `first_page_gp < page_samples` (Warning).
    NegativeStartGranule { first_page_gp: i64, page_samples: i64 },
    /// `page_gp < prev_gp` on a subsequent audio page (Warning).
    GranuleRegression { prev_gp: i64, page_gp: i64 },
    /// Non-first audio page with no sequence gap has `page_gp > prev_gp + page_samples` (Warning).
    GranuleJumpAhead { expected_gp: i64, page_gp: i64 },
    /// Non-EOS page has `prev_gp <= page_gp < prev_gp + page_samples` (Warning).
    PrematureEndTrim { expected_gp: i64, page_gp: i64 },
    /// Page has 0 completed packets but `page_gp != -1` (Warning).
    NonNegativeGranuleWithNoPackets { page_gp: i64 },
    /// Page has `>= 1` completed packets but `page_gp < 0` (Warning).
    MissingGranuleOnCompletedPage,
    /// EOS end-trim `> last_packet_samples` and `<= eos_page_samples` (Warning).
    ExcessiveEndTrimPacket {
        trimmed: u64,
        last_packet_samples: u64,
    },
    /// EOS end-trim `> eos_page_samples` (Error).
    ExcessiveEndTrimPage { trimmed: u64, page_samples: u64 },
    /// `eos_gp - pcm_start < pre_skip` (Error).
    NegativeDuration {
        pcm_start: i64,
        eos_gp: i64,
        pre_skip: u16,
    },
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl GranuleDiagnostic {
    /// Returns the RFC 7845 / `opusinfo` severity of this diagnostic.
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        ensures
            (ret == DiagnosticSeverity::Error) <==> (
                self matches GranuleDiagnostic::ExcessiveEndTrimPage { .. }
                || self matches GranuleDiagnostic::NegativeDuration { .. }
            ),
    ))]
    pub const fn severity(&self) -> DiagnosticSeverity {
        match self {
            Self::ExcessiveEndTrimPage { .. } | Self::NegativeDuration { .. } => {
                DiagnosticSeverity::Error
            }
            Self::LowPreSkip { .. }
            | Self::HighMuxingDelay { .. }
            | Self::NegativeStartGranule { .. }
            | Self::GranuleRegression { .. }
            | Self::GranuleJumpAhead { .. }
            | Self::PrematureEndTrim { .. }
            | Self::NonNegativeGranuleWithNoPackets { .. }
            | Self::MissingGranuleOnCompletedPage
            | Self::ExcessiveEndTrimPacket { .. } => DiagnosticSeverity::Warning,
        }
    }
}

#[cfg(not(verus_keep_ghost))]
impl GranuleDiagnostic {
    /// Formats a human-readable diagnostic message compatible with `opusinfo`.
    pub fn message(&self) -> String {
        match *self {
            Self::LowPreSkip { pre_skip } => {
                format!("Pre-skip ({pre_skip}) is smaller than recommended minimum 120 samples")
            }
            Self::HighMuxingDelay { page_samples } => {
                format!(
                    "High muxing delay: single page contains {page_samples} samples (>= {HIGH_MUXING_DELAY_SAMPLES})"
                )
            }
            Self::NegativeStartGranule {
                first_page_gp,
                page_samples,
            } => {
                format!(
                    "Negative start granule: first non-EOS audio page granule ({first_page_gp}) < decoded samples ({page_samples})"
                )
            }
            Self::GranuleRegression { prev_gp, page_gp } => {
                format!("Granule position decreases from {prev_gp} to {page_gp}")
            }
            Self::GranuleJumpAhead {
                expected_gp,
                page_gp,
            } => {
                format!("Granule position jumps ahead to {page_gp} (expected {expected_gp})")
            }
            Self::PrematureEndTrim {
                expected_gp,
                page_gp,
            } => {
                format!(
                    "Premature end trimming on non-EOS page: granule {page_gp} < expected {expected_gp}"
                )
            }
            Self::NonNegativeGranuleWithNoPackets { page_gp } => {
                format!(
                    "Page with zero completed packets has granule position {page_gp} instead of -1"
                )
            }
            Self::MissingGranuleOnCompletedPage => {
                String::from("Page with completed packets has negative granule position (-1)")
            }
            Self::ExcessiveEndTrimPacket {
                trimmed,
                last_packet_samples,
            } => {
                format!(
                    "Excessive end trimming: {trimmed} samples trimmed (> last packet {last_packet_samples} samples)"
                )
            }
            Self::ExcessiveEndTrimPage {
                trimmed,
                page_samples,
            } => {
                format!(
                    "Invalid end trimming: {trimmed} samples trimmed (> EOS page {page_samples} samples)"
                )
            }
            Self::NegativeDuration {
                pcm_start,
                eos_gp,
                pre_skip,
            } => {
                format!(
                    "Negative stream duration: eos granule {eos_gp} - start {pcm_start} < pre-skip {pre_skip}"
                )
            }
        }
    }
}

/// Initial stream granule origin computed from the first audio page.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InitialGranuleResult {
    /// Non-negative 48 kHz granule origin (`0` for normal / single-page EOS short streams;
    /// `first_page_gp - first_page_samples` for live streams with an initial offset).
    pub pcm_start: i64,
    /// `true` iff `first_page_gp < first_page_samples && !is_eos`.
    pub negative_start_warning: bool,
}

/// Decoded sample window to emit for a single page or packet after `pre_skip` and `end_trim`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcmWindow {
    /// Samples skipped at the beginning of this span for `pre_skip`.
    pub skip_from_start: u64,
    /// Samples trimmed at the end of this span for EOS end-trimming.
    pub trim_from_end: u64,
    /// Starting sample index in the decoded buffer (`== skip_from_start`).
    pub emit_start: u64,
    /// Number of samples to emit (`== decoded_samples - skip_from_start - trim_from_end`).
    pub emit_len: u64,
    /// Remaining `pre_skip` after processing this span.
    pub remaining_pre_skip: u64,
}

/// Stream-wide aggregate accounting for gapless `plan_stream_windows`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamWindowSummary {
    pub total_decoded: u64,
    pub total_skipped: u64,
    pub total_trimmed: u64,
    pub total_emitted: u64,
    pub remaining_pre_skip: u64,
}

/// Per-page granule observation output produced by `GranuleTracker::observe_audio_page`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageGranuleReport {
    pub window: PcmWindow,
    pub end_trim: u64,
    pub diagnostics: Vec<GranuleDiagnostic>,
}

#[cfg(verus_keep_ghost)]
verus! {

pub open spec fn spec_sum_u64(s: Seq<u64>) -> nat
    decreases s.len(),
{
    if s.len() == 0 {
        0nat
    } else {
        spec_sum_u64(s.subrange(0, s.len() - 1)) + (s[s.len() - 1] as nat)
    }
}

pub open spec fn spec_sum_emit(ws: Seq<PcmWindow>) -> nat
    decreases ws.len(),
{
    if ws.len() == 0 {
        0nat
    } else {
        spec_sum_emit(ws.subrange(0, ws.len() - 1)) + (ws[ws.len() - 1].emit_len as nat)
    }
}

pub proof fn lemma_sum_u64_push(s: Seq<u64>, x: u64)
    ensures
        spec_sum_u64(s.push(x)) == spec_sum_u64(s) + (x as nat),
{
    let p = s.push(x);
    assert(p.subrange(0, p.len() - 1) =~= s);
}

pub proof fn lemma_sum_emit_push(ws: Seq<PcmWindow>, w: PcmWindow)
    ensures
        spec_sum_emit(ws.push(w)) == spec_sum_emit(ws) + (w.emit_len as nat),
{
    let p = ws.push(w);
    assert(p.subrange(0, p.len() - 1) =~= ws);
}

pub proof fn lemma_sum_u64_prefix_le(s: Seq<u64>, k: int)
    requires
        0 <= k <= s.len(),
    ensures
        spec_sum_u64(s.subrange(0, k)) <= spec_sum_u64(s),
    decreases s.len() - k,
{
    if k == s.len() {
        assert(s.subrange(0, k) =~= s);
    } else {
        let sub_next = s.subrange(0, k + 1);
        assert(sub_next.subrange(0, k) =~= s.subrange(0, k));
        lemma_sum_u64_prefix_le(s, k + 1);
    }
}

} // verus!

/// Checks `pre_skip` against the RFC 7845 2.5 ms (`120` samples) recommendation.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (pre_skip < MIN_RECOMMENDED_PRESKIP) ==> (ret == Some(GranuleDiagnostic::LowPreSkip { pre_skip })),
        (pre_skip >= MIN_RECOMMENDED_PRESKIP) ==> (ret is None),
))]
pub const fn check_preskip(pre_skip: u16) -> Option<GranuleDiagnostic> {
    if pre_skip < MIN_RECOMMENDED_PRESKIP {
        Some(GranuleDiagnostic::LowPreSkip { pre_skip })
    } else {
        None
    }
}

/// Overflow-free `end_gp - start_gp` across all `i64` pairs.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (i64::MIN as int <= (end_gp as int) - (start_gp as int) <= i64::MAX as int)
            ==> (ret == Some(((end_gp as int) - (start_gp as int)) as i64)),
        ((end_gp as int) - (start_gp as int) < i64::MIN as int
            || (end_gp as int) - (start_gp as int) > i64::MAX as int)
            ==> (ret is None),
))]
pub const fn granule_diff(end_gp: i64, start_gp: i64) -> Option<i64> {
    let diff: i128 = (end_gp as i128) - (start_gp as i128);
    if diff < (i64::MIN as i128) || diff > (i64::MAX as i128) {
        None
    } else {
        Some(diff as i64)
    }
}

/// Overflow-free `gp + delta` across all `i64` pairs.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (i64::MIN as int <= (gp as int) + (delta as int) <= i64::MAX as int)
            ==> (ret == Some(((gp as int) + (delta as int)) as i64)),
        ((gp as int) + (delta as int) < i64::MIN as int
            || (gp as int) + (delta as int) > i64::MAX as int)
            ==> (ret is None),
))]
pub const fn granule_add(gp: i64, delta: i64) -> Option<i64> {
    let sum: i128 = (gp as i128) + (delta as i128);
    if sum < (i64::MIN as i128) || sum > (i64::MAX as i128) {
        None
    } else {
        Some(sum as i64)
    }
}

/// Converts a stream granule position `gp` to playable 48 kHz PCM position
/// `gp - pcm_start - pre_skip` with zero `i64` overflow and zero `u64` underflow.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (gp < 0 || pcm_start < 0
            || (gp as int) - (pcm_start as int) - (pre_skip as int) < 0
            || (gp as int) - (pcm_start as int) - (pre_skip as int) > i64::MAX as int)
            ==> (ret matches Err(OggOpusError::BadTimestamp)),
        (gp >= 0 && pcm_start >= 0
            && 0 <= (gp as int) - (pcm_start as int) - (pre_skip as int) <= i64::MAX as int)
            ==> (ret matches Ok(v) && v as int == (gp as int) - (pcm_start as int) - (pre_skip as int)),
))]
pub const fn granule_to_pcm_pos(
    gp: i64,
    pcm_start: i64,
    pre_skip: u16,
) -> Result<i64, OggOpusError> {
    if gp < 0 || pcm_start < 0 {
        return Err(OggOpusError::BadTimestamp);
    }
    let pcm: i128 = (gp as i128) - (pcm_start as i128) - (pre_skip as i128);
    if pcm < 0 || pcm > (i64::MAX as i128) {
        Err(OggOpusError::BadTimestamp)
    } else {
        Ok(pcm as i64)
    }
}

/// Computes exact RFC 7845 §4 playable PCM duration `(eos_gp - pcm_start - pre_skip)` in 48 kHz
/// samples, returning `Err(OggOpusError::BadTimestamp)` on negative duration without underflow.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (eos_gp < 0 || pcm_start < 0
            || (eos_gp as int) - (pcm_start as int) - (pre_skip as int) < 0
            || (eos_gp as int) - (pcm_start as int) - (pre_skip as int) > i64::MAX as int)
            ==> (ret matches Err(OggOpusError::BadTimestamp)),
        (eos_gp >= 0 && pcm_start >= 0
            && 0 <= (eos_gp as int) - (pcm_start as int) - (pre_skip as int) <= i64::MAX as int)
            ==> (ret matches Ok(v) && v as int == (eos_gp as int) - (pcm_start as int) - (pre_skip as int)),
))]
pub const fn stream_pcm_duration(
    pcm_start: i64,
    eos_gp: i64,
    pre_skip: u16,
) -> Result<i64, OggOpusError> {
    granule_to_pcm_pos(eos_gp, pcm_start, pre_skip)
}

/// Computes the stream's initial granule origin `pcm_start` from the first audio page.
///
/// Handles standard streams (`pcm_start == 0`), live streams with initial granule offset
/// (`pcm_start == first_page_gp - first_page_samples`), RFC 7845 §4.5 legal single-page EOS
/// short trims (`pcm_start == 0`, no warning), and non-EOS negative-start pages (warning).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (first_page_gp < 0 || first_page_samples < 0)
            ==> (ret matches Err(OggOpusError::BadTimestamp)),
        (first_page_gp >= 0 && first_page_samples >= 0 && first_page_gp >= first_page_samples)
            ==> (ret matches Ok(r)
                && r.pcm_start == first_page_gp - first_page_samples
                && !r.negative_start_warning),
        (first_page_gp >= 0 && first_page_samples >= 0 && first_page_gp < first_page_samples && is_eos)
            ==> (ret matches Ok(r)
                && r.pcm_start == 0
                && !r.negative_start_warning),
        (first_page_gp >= 0 && first_page_samples >= 0 && first_page_gp < first_page_samples && !is_eos)
            ==> (ret matches Ok(r)
                && r.pcm_start == 0
                && r.negative_start_warning),
))]
pub const fn compute_pcm_start(
    first_page_gp: i64,
    first_page_samples: i64,
    is_eos: bool,
) -> Result<InitialGranuleResult, OggOpusError> {
    if first_page_gp < 0 || first_page_samples < 0 {
        return Err(OggOpusError::BadTimestamp);
    }
    if first_page_gp >= first_page_samples {
        Ok(InitialGranuleResult {
            pcm_start: first_page_gp - first_page_samples,
            negative_start_warning: false,
        })
    } else if is_eos {
        Ok(InitialGranuleResult {
            pcm_start: 0,
            negative_start_warning: false,
        })
    } else {
        Ok(InitialGranuleResult {
            pcm_start: 0,
            negative_start_warning: true,
        })
    }
}

/// Computes the exact gapless output window for a single decoded span (`decoded_samples`)
/// given `remaining_pre_skip` and `end_trim`, with zero overflow/underflow.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret.skip_from_start == if remaining_pre_skip <= decoded_samples {
            remaining_pre_skip
        } else {
            decoded_samples
        },
        (ret.trim_from_end as int) == if (end_trim as int) <= (decoded_samples as int) - (ret.skip_from_start as int) {
            end_trim as int
        } else {
            (decoded_samples as int) - (ret.skip_from_start as int)
        },
        ret.emit_start == ret.skip_from_start,
        (ret.emit_start as int) + (ret.emit_len as int) <= decoded_samples as int,
        (ret.emit_len as int) == (decoded_samples as int) - (ret.skip_from_start as int) - (ret.trim_from_end as int),
        (ret.remaining_pre_skip as int) == (remaining_pre_skip as int) - (ret.skip_from_start as int),
        ((remaining_pre_skip as int) + (end_trim as int) <= decoded_samples as int) ==> (
            ret.skip_from_start == remaining_pre_skip
            && ret.trim_from_end == end_trim
            && (ret.emit_len as int) == (decoded_samples as int) - (remaining_pre_skip as int) - (end_trim as int)
            && ret.remaining_pre_skip == 0
        ),
))]
pub const fn compute_pcm_window(
    decoded_samples: u64,
    remaining_pre_skip: u64,
    end_trim: u64,
) -> PcmWindow {
    let skip_from_start = if remaining_pre_skip <= decoded_samples {
        remaining_pre_skip
    } else {
        decoded_samples
    };
    let after_skip = decoded_samples - skip_from_start;
    let trim_from_end = if end_trim <= after_skip {
        end_trim
    } else {
        after_skip
    };
    let emit_len = after_skip - trim_from_end;
    let next_pre_skip = remaining_pre_skip - skip_from_start;
    PcmWindow {
        skip_from_start,
        trim_from_end,
        emit_start: skip_from_start,
        emit_len,
        remaining_pre_skip: next_pre_skip,
    }
}

/// Plans gapless output windows across a sequence of pages (`page_samples`), applying
/// `pre_skip` from the beginning and `end_trim` on the final EOS page.
///
/// Formally proves Theorem 3 stream-wide sample conservation:
/// `sum(emit_len) == total_decoded - total_skipped - total_trimmed`, and
/// `total_emitted == sum(page_samples) - pre_skip - end_trim` whenever valid.
///
/// # Preconditions
///
/// The mathematical sum of `page_samples` must not exceed `u64::MAX`
/// (`spec_sum_u64(page_samples@) <= u64::MAX`, enforced statically by Verus).
/// Violating this precondition in unverified plain-Rust builds may overflow
/// `total_decoded` (panicking in debug builds or wrapping in release builds).
/// For untrusted streaming page inputs, prefer [`GranuleTracker::observe_audio_page`],
/// which uses saturating accounting.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        spec_sum_u64(page_samples@) <= u64::MAX as nat,
    ensures
        ret.0@.len() == page_samples@.len(),
        ret.1.total_decoded as nat == spec_sum_u64(page_samples@),
        ret.1.total_emitted as nat == spec_sum_emit(ret.0@),
        (ret.1.total_emitted as int)
            == (ret.1.total_decoded as int) - (ret.1.total_skipped as int) - (ret.1.total_trimmed as int),
        (ret.1.total_skipped as int) + (ret.1.remaining_pre_skip as int) == pre_skip as int,
        forall|k: int| 0 <= k < page_samples@.len() ==> (
            (ret.0@[k].emit_start as int) + (ret.0@[k].emit_len as int) <= (#[trigger] page_samples@[k] as int)
        ),
        (page_samples@.len() > 0
            && (pre_skip as nat) + (end_trim as nat) <= spec_sum_u64(page_samples@)
            && (end_trim as nat) <= (page_samples@[page_samples@.len() - 1] as nat))
            ==> (
                ret.1.total_skipped == pre_skip as u64
                && ret.1.total_trimmed == end_trim
                && ret.1.remaining_pre_skip == 0u64
                && (ret.1.total_emitted as nat)
                    == spec_sum_u64(page_samples@) - (pre_skip as nat) - (end_trim as nat)
            ),
))]
pub fn plan_stream_windows(
    page_samples: &[u64],
    pre_skip: u16,
    end_trim: u64,
) -> (Vec<PcmWindow>, StreamWindowSummary) {
    let n = page_samples.len();
    let mut windows: Vec<PcmWindow> = Vec::with_capacity(n);
    let mut rem_skip: u64 = pre_skip as u64;
    let mut total_decoded: u64 = 0;
    let mut total_skipped: u64 = 0;
    let mut total_trimmed: u64 = 0;
    let mut total_emitted: u64 = 0;
    let mut i: usize = 0;

    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= i <= n,
            n == page_samples@.len(),
            spec_sum_u64(page_samples@) <= u64::MAX as nat,
            windows@.len() == i as int,
            total_decoded as nat == spec_sum_u64(page_samples@.subrange(0, i as int)),
            total_emitted as nat == spec_sum_emit(windows@),
            (total_skipped as int) + (rem_skip as int) == pre_skip as int,
            total_skipped <= total_decoded,
            total_trimmed <= total_decoded - total_skipped,
            total_emitted == total_decoded - total_skipped - total_trimmed,
            (rem_skip > 0u64) ==> (total_skipped == total_decoded),
            (i < n) ==> (total_trimmed == 0u64),
            forall|k: int| 0 <= k < i ==> (
                (windows@[k].emit_start as int) + (windows@[k].emit_len as int)
                    <= (#[trigger] page_samples@[k] as int)
            ),
            (i == n && n > 0
                && (pre_skip as nat) + (end_trim as nat) <= spec_sum_u64(page_samples@)
                && (end_trim as nat) <= (page_samples@[n - 1] as nat))
                ==> (
                    total_skipped == pre_skip as u64
                    && total_trimmed == end_trim
                    && rem_skip == 0u64
                ),
        decreases n - i,
    ))]
    while i < n {
        let ps = page_samples[i];
        let is_last = i + 1 == n;
        let page_trim = if is_last { end_trim } else { 0u64 };
        let w = compute_pcm_window(ps, rem_skip, page_trim);

        #[cfg(verus_keep_ghost)]
        proof! {
            let prev_prefix = page_samples@.subrange(0, i as int);
            let next_prefix = page_samples@.subrange(0, (i + 1) as int);
            assert(next_prefix =~= prev_prefix.push(ps));
            lemma_sum_u64_push(prev_prefix, ps);
            lemma_sum_u64_prefix_le(page_samples@, (i + 1) as int);
            lemma_sum_emit_push(windows@, w);
            if is_last {
                assert(next_prefix =~= page_samples@);
            }
        }

        windows.push(w);
        total_decoded += ps;
        total_skipped += w.skip_from_start;
        total_trimmed += w.trim_from_end;
        total_emitted += w.emit_len;
        rem_skip = w.remaining_pre_skip;
        i += 1;
    }

    #[cfg(verus_keep_ghost)]
    proof! {
        assert(page_samples@.subrange(0, n as int) =~= page_samples@);
    }

    let summary = StreamWindowSummary {
        total_decoded,
        total_skipped,
        total_trimmed,
        total_emitted,
        remaining_pre_skip: rem_skip,
    };
    (windows, summary)
}

/// Stateful RFC 7845 §4 granule & gapless window tracker shared by `OggOpusFile` and `opusinfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GranuleTracker {
    pre_skip: u16,
    remaining_pre_skip: u64,
    pcm_start: Option<i64>,
    prev_gp: Option<i64>,
    last_gp: Option<i64>,
    saw_audio_page: bool,
    saw_eos: bool,
    total_decoded: u64,
    total_skipped: u64,
    total_trimmed: u64,
    total_emitted: u64,
}

impl GranuleTracker {
    /// Creates a new tracker for a logical Ogg Opus stream with the given `pre_skip`.
    pub const fn new(pre_skip: u16) -> Self {
        Self {
            pre_skip,
            remaining_pre_skip: pre_skip as u64,
            pcm_start: None,
            prev_gp: None,
            last_gp: None,
            saw_audio_page: false,
            saw_eos: false,
            total_decoded: 0,
            total_skipped: 0,
            total_trimmed: 0,
            total_emitted: 0,
        }
    }

    /// Checks header-level timing diagnostics (`pre_skip < 120`).
    pub const fn check_header_diagnostics(&self) -> Option<GranuleDiagnostic> {
        check_preskip(self.pre_skip)
    }

    /// Returns the inferred stream granule origin `pcm_start` once the first audio page is seen.
    pub const fn pcm_start(&self) -> Option<i64> {
        self.pcm_start
    }

    /// Returns the most recently observed non-negative granule position.
    pub const fn last_gp(&self) -> Option<i64> {
        self.last_gp
    }

    /// Returns the remaining `pre_skip` samples yet to be discarded.
    pub const fn remaining_pre_skip(&self) -> u64 {
        self.remaining_pre_skip
    }

    /// Returns whether EOS has been observed on this stream.
    pub const fn saw_eos(&self) -> bool {
        self.saw_eos
    }

    /// Returns cumulative accounting totals across all observed audio pages.
    pub const fn summary(&self) -> StreamWindowSummary {
        StreamWindowSummary {
            total_decoded: self.total_decoded,
            total_skipped: self.total_skipped,
            total_trimmed: self.total_trimmed,
            total_emitted: self.total_emitted,
            remaining_pre_skip: self.remaining_pre_skip,
        }
    }

    /// Observes one audio page and returns its gapless PCM window, end-trim amount, and diagnostics.
    pub fn observe_audio_page(
        &mut self,
        page_gp: i64,
        page_samples: i64,
        completed_packets: u32,
        last_packet_samples: i64,
        is_eos: bool,
        has_seq_gap: bool,
    ) -> Result<PageGranuleReport, OggOpusError> {
        if page_samples < 0 || last_packet_samples < 0 {
            return Err(OggOpusError::InvalidArgument);
        }

        let mut diagnostics = Vec::new();
        if page_samples >= HIGH_MUXING_DELAY_SAMPLES {
            diagnostics.push(GranuleDiagnostic::HighMuxingDelay { page_samples });
        }

        if completed_packets == 0 {
            if page_gp != GRANULE_UNSET {
                diagnostics.push(GranuleDiagnostic::NonNegativeGranuleWithNoPackets { page_gp });
            }
            if is_eos {
                self.saw_eos = true;
                if let (Some(start), Some(last)) = (self.pcm_start, self.last_gp) {
                    if stream_pcm_duration(start, last, self.pre_skip).is_err() {
                        diagnostics.push(GranuleDiagnostic::NegativeDuration {
                            pcm_start: start,
                            eos_gp: last,
                            pre_skip: self.pre_skip,
                        });
                    }
                }
            }
            let window = compute_pcm_window(0, self.remaining_pre_skip, 0);
            return Ok(PageGranuleReport {
                window,
                end_trim: 0,
                diagnostics,
            });
        }

        let page_samples_u64 = page_samples as u64;
        if page_gp < 0 {
            diagnostics.push(GranuleDiagnostic::MissingGranuleOnCompletedPage);
            self.saw_audio_page = true;
            if is_eos {
                self.saw_eos = true;
            }
            let window = compute_pcm_window(page_samples_u64, self.remaining_pre_skip, 0);
            self.remaining_pre_skip = window.remaining_pre_skip;
            self.total_decoded = self.total_decoded.saturating_add(page_samples_u64);
            self.total_skipped = self.total_skipped.saturating_add(window.skip_from_start);
            self.total_emitted = self.total_emitted.saturating_add(window.emit_len);
            return Ok(PageGranuleReport {
                window,
                end_trim: 0,
                diagnostics,
            });
        }

        self.saw_audio_page = true;

        let end_trim: u64 = if let Some(prev) = self.prev_gp {
            if page_gp < prev {
                diagnostics.push(GranuleDiagnostic::GranuleRegression {
                    prev_gp: prev,
                    page_gp,
                });
            }
            let expected_gp_128 = (prev as i128) + (page_samples as i128);
            let expected_clamped = if expected_gp_128 > (i64::MAX as i128) {
                i64::MAX
            } else {
                expected_gp_128 as i64
            };
            if !has_seq_gap && (page_gp as i128) > expected_gp_128 {
                diagnostics.push(GranuleDiagnostic::GranuleJumpAhead {
                    expected_gp: expected_clamped,
                    page_gp,
                });
            }
            if !is_eos && page_gp >= prev && (page_gp as i128) < expected_gp_128 {
                diagnostics.push(GranuleDiagnostic::PrematureEndTrim {
                    expected_gp: expected_clamped,
                    page_gp,
                });
            }
            if is_eos && (page_gp as i128) < expected_gp_128 {
                (expected_gp_128 - (page_gp as i128)) as u64
            } else {
                0
            }
        } else {
            let init = compute_pcm_start(page_gp, page_samples, is_eos)?;
            self.pcm_start = Some(init.pcm_start);
            if init.negative_start_warning {
                diagnostics.push(GranuleDiagnostic::NegativeStartGranule {
                    first_page_gp: page_gp,
                    page_samples,
                });
            }
            let expected_gp_128 = (init.pcm_start as i128) + (page_samples as i128);
            if is_eos && (page_gp as i128) < expected_gp_128 {
                (expected_gp_128 - (page_gp as i128)) as u64
            } else {
                0
            }
        };

        if is_eos && end_trim > 0 {
            if end_trim > page_samples_u64 {
                diagnostics.push(GranuleDiagnostic::ExcessiveEndTrimPage {
                    trimmed: end_trim,
                    page_samples: page_samples_u64,
                });
            } else if end_trim > (last_packet_samples as u64) {
                diagnostics.push(GranuleDiagnostic::ExcessiveEndTrimPacket {
                    trimmed: end_trim,
                    last_packet_samples: last_packet_samples as u64,
                });
            }
        }

        if is_eos {
            let start = self.pcm_start.unwrap_or_default();
            if stream_pcm_duration(start, page_gp, self.pre_skip).is_err() {
                diagnostics.push(GranuleDiagnostic::NegativeDuration {
                    pcm_start: start,
                    eos_gp: page_gp,
                    pre_skip: self.pre_skip,
                });
            }
            self.saw_eos = true;
        }

        self.prev_gp = Some(page_gp);
        self.last_gp = Some(page_gp);

        let window = compute_pcm_window(page_samples_u64, self.remaining_pre_skip, end_trim);
        self.remaining_pre_skip = window.remaining_pre_skip;
        self.total_decoded = self.total_decoded.saturating_add(page_samples_u64);
        self.total_skipped = self.total_skipped.saturating_add(window.skip_from_start);
        self.total_trimmed = self.total_trimmed.saturating_add(window.trim_from_end);
        self.total_emitted = self.total_emitted.saturating_add(window.emit_len);

        Ok(PageGranuleReport {
            window,
            end_trim,
            diagnostics,
        })
    }

    /// Computes total playable stream duration in 48 kHz samples.
    ///
    /// Returns `Ok(0)` for valid 0-audio-packet streams, or `Err(OggOpusError::BadTimestamp)`
    /// when `eos_gp - pcm_start < pre_skip`.
    pub const fn pcm_duration(&self) -> Result<i64, OggOpusError> {
        if !self.saw_audio_page {
            return Ok(0);
        }
        let start = match self.pcm_start {
            Some(s) => s,
            None => 0,
        };
        let last = match self.last_gp {
            Some(g) => g,
            None => return Err(OggOpusError::BadTimestamp),
        };
        stream_pcm_duration(start, last, self.pre_skip)
    }
}
