//! RFC 7845 §4.6 80 ms pre-roll target computation, verified bisection loop termination,
//! and chained-link seek target resolution (Verus Q1 Theorem 4).

use crate::OggOpusError;

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// RFC 7845 §4.6 80 ms decoder convergence pre-roll at 48 kHz (`80 * 48 = 3,840` samples).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const PREROLL_SAMPLES: i64 = 3_840;

/// Byte-offset bisection bracket `[lo, hi]` with strictly decreasing variant `hi - lo`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BisectState {
    pub lo: u64,
    pub hi: u64,
}

/// Metadata describing a single logical link in a (possibly chained) Ogg Opus stream.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkSpan {
    /// Cumulative 48 kHz PCM start offset of this link (`0` for link 0).
    pub pcm_offset_start: i64,
    /// Playable 48 kHz PCM duration of this link (`>= 0`).
    pub pcm_duration: i64,
    /// Initial 48 kHz granule origin of this link (`>= 0`).
    pub pcm_start: i64,
    /// `OpusHead.pre_skip` of this link.
    pub pre_skip: u16,
    /// Byte offset of the first audio page (after `OpusTags`).
    pub data_offset: u64,
    /// Byte offset immediately after the link's EOS page.
    pub end_offset: u64,
}

/// Resolved seek target within a specific chained link, including the 80 ms pre-roll granule.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkSeekTarget {
    pub link_index: usize,
    pub local_pcm_offset: i64,
    pub target_gp: i64,
    pub preroll_gp: i64,
}

#[cfg(verus_keep_ghost)]
verus! {

pub open spec fn spec_non_decreasing(s: Seq<i64>) -> bool {
    forall|i: int, j: int| 0 <= i <= j < s.len() ==> s[i] <= s[j]
}

} // verus!

/// Computes the RFC 7845 §4.6 80 ms pre-roll granule target `max(pcm_start, target_gp - 3840)`
/// with zero `i64` overflow across the entire `i64` range.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        pcm_start <= target_gp,
    ensures
        pcm_start <= ret,
        ret <= target_gp,
        (target_gp as int) - (ret as int) <= PREROLL_SAMPLES as int,
        (target_gp as int) - (pcm_start as int) >= PREROLL_SAMPLES as int
            ==> (ret as int) == (target_gp as int) - (PREROLL_SAMPLES as int),
        (target_gp as int) - (pcm_start as int) < PREROLL_SAMPLES as int
            ==> ret == pcm_start,
))]
pub const fn compute_preroll_target(pcm_start: i64, target_gp: i64) -> i64 {
    let shifted: i128 = (target_gp as i128) - (PREROLL_SAMPLES as i128);
    if shifted <= (pcm_start as i128) {
        pcm_start
    } else {
        shifted as i64
    }
}

/// Checked runtime wrapper around [`compute_preroll_target`] returning
/// `Err(OggOpusError::InvalidArgument)` if `pcm_start > target_gp`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (pcm_start > target_gp) ==> (ret matches Err(OggOpusError::InvalidArgument)),
        (pcm_start <= target_gp) ==> (
            ret matches Ok(v)
            && pcm_start <= v
            && v <= target_gp
            && (target_gp as int) - (v as int) <= PREROLL_SAMPLES as int
        ),
))]
pub const fn compute_preroll_target_checked(
    pcm_start: i64,
    target_gp: i64,
) -> Result<i64, OggOpusError> {
    if pcm_start > target_gp {
        Err(OggOpusError::InvalidArgument)
    } else {
        Ok(compute_preroll_target(pcm_start, target_gp))
    }
}

/// Overflow-free midpoint `lo + (hi - lo) / 2` over the full `u64` range (`0..=u64::MAX`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        lo < hi,
    ensures
        lo <= ret,
        ret < hi,
        (hi - lo >= 2) ==> (lo < ret && ret < hi),
        (ret as int) == (lo as int) + ((hi as int) - (lo as int)) / 2,
))]
pub const fn bisect_midpoint(lo: u64, hi: u64) -> u64 {
    lo + (hi - lo) / 2
}

/// Single verified bisection narrowing step proving strict decrease `(hi' - lo') < (hi - lo)`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        lo < hi,
    ensures
        lo <= ret.0,
        ret.0 <= ret.1,
        ret.1 <= hi,
        (ret.1 - ret.0) < (hi - lo),
        (hi - lo >= 2 && probe_gp <= target_gp)
            ==> (ret.0 == lo + (hi - lo) / 2 && ret.1 == hi),
        (hi - lo >= 2 && probe_gp > target_gp)
            ==> (ret.0 == lo && ret.1 == lo + (hi - lo) / 2),
        (hi - lo == 1) ==> (ret.0 == lo && ret.1 == lo),
))]
pub const fn bisect_step(lo: u64, hi: u64, probe_gp: i64, target_gp: i64) -> (u64, u64) {
    if hi - lo == 1 {
        (lo, lo)
    } else {
        let mid = bisect_midpoint(lo, hi);
        if probe_gp <= target_gp {
            (mid, hi)
        } else {
            (lo, mid)
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl BisectState {
    /// Creates a new bisection bracket `[lo, hi]`, rejecting `lo > hi`.
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        ensures
            (lo > hi) ==> (ret matches Err(OggOpusError::InvalidArgument)),
            (lo <= hi) ==> (ret matches Ok(s) && s.lo == lo && s.hi == hi),
    ))]
    pub const fn new(lo: u64, hi: u64) -> Result<Self, OggOpusError> {
        if lo > hi {
            Err(OggOpusError::InvalidArgument)
        } else {
            Ok(Self { lo, hi })
        }
    }

    /// Returns the current bracket span `hi - lo`.
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        requires
            self.lo <= self.hi,
        ensures
            ret == self.hi - self.lo,
    ))]
    pub const fn span(&self) -> u64 {
        self.hi - self.lo
    }

    /// Returns `true` when the bracket cannot be split strictly further (`hi - lo <= 1`).
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        requires
            self.lo <= self.hi,
        ensures
            ret == (self.hi - self.lo <= 1),
    ))]
    pub const fn is_converged(&self) -> bool {
        self.hi - self.lo <= 1
    }

    /// Returns the overflow-free midpoint of this bracket.
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        requires
            self.lo < self.hi,
        ensures
            self.lo <= ret,
            ret < self.hi,
            (self.hi - self.lo >= 2) ==> (self.lo < ret && ret < self.hi),
    ))]
    pub const fn midpoint(&self) -> u64 {
        bisect_midpoint(self.lo, self.hi)
    }

    /// Performs one standard bisection step, strictly reducing `span()`.
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        requires
            self.lo < self.hi,
        ensures
            self.lo <= ret.lo,
            ret.lo <= ret.hi,
            ret.hi <= self.hi,
            (ret.hi - ret.lo) < (self.hi - self.lo),
    ))]
    pub const fn step(&self, probe_gp: i64, target_gp: i64) -> Self {
        let (lo, hi) = bisect_step(self.lo, self.hi, probe_gp, target_gp);
        Self { lo, hi }
    }

    /// Advances an Ogg byte-offset bisection bracket given an optional page offset discovered
    /// at or after `mid = self.midpoint()`, proving strict span decrease.
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        requires
            self.lo <= self.hi,
            self.hi - self.lo >= 2,
        ensures
            self.lo <= ret.lo,
            ret.lo < ret.hi,
            ret.hi <= self.hi,
            (ret.hi - ret.lo) < (self.hi - self.lo),
    ))]
    pub const fn step_with_page_offset(
        &self,
        page_offset: Option<u64>,
        probe_gp: i64,
        target_gp: i64,
    ) -> Self {
        let mid = bisect_midpoint(self.lo, self.hi);
        match page_offset {
            None => Self {
                lo: self.lo,
                hi: mid,
            },
            Some(po) => {
                if probe_gp <= target_gp {
                    let next_lo = if po >= mid && po < self.hi { po } else { mid };
                    Self {
                        lo: next_lo,
                        hi: self.hi,
                    }
                } else {
                    Self {
                        lo: self.lo,
                        hi: mid,
                    }
                }
            }
        }
    }
}

/// Pure verified bisection search over a non-decreasing slice of page granule positions.
///
/// Proves formal termination (`decreases hi - lo`), zero bounds checks, and exact floor-index
/// optimality: returns the greatest index `i` with `page_granules[i] <= target_gp`, or `0` if
/// the slice is empty or `page_granules[0] > target_gp`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        page_granules@.len() == 0 ==> ret == 0,
        page_granules@.len() > 0 ==> ret < page_granules@.len(),
        (page_granules@.len() > 0 && spec_non_decreasing(page_granules@) && page_granules@[0] > target_gp)
            ==> ret == 0,
        (page_granules@.len() > 0 && spec_non_decreasing(page_granules@) && page_granules@[0] <= target_gp)
            ==> (
                page_granules@[ret as int] <= target_gp
                && ((ret as int) + 1 < page_granules@.len() ==> page_granules@[(ret as int) + 1] > target_gp)
            ),
))]
pub fn bisect_search(page_granules: &[i64], target_gp: i64) -> usize {
    let n = page_granules.len();
    if n == 0 {
        return 0;
    }
    if page_granules[0] > target_gp {
        return 0;
    }
    let mut lo: usize = 0;
    let mut hi: usize = n;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            n == page_granules@.len(),
            0 <= lo < hi <= n,
            page_granules@[0] <= target_gp,
            spec_non_decreasing(page_granules@) ==> (
                page_granules@[lo as int] <= target_gp
                && (hi < n ==> page_granules@[hi as int] > target_gp)
            ),
        ensures
            hi - lo <= 1,
        decreases hi - lo,
    ))]
    while hi - lo > 1 {
        let mid_u64 = bisect_midpoint(lo as u64, hi as u64);
        let mid = mid_u64 as usize;
        if mid >= n {
            break;
        }
        let probe_gp = page_granules[mid];
        let (next_lo, next_hi) = bisect_step(lo as u64, hi as u64, probe_gp, target_gp);
        lo = next_lo as usize;
        hi = next_hi as usize;
    }
    lo
}

/// Validates a requested PCM seek target against `[0, total_pcm]`.
///
/// Returns `Err(OggOpusError::InvalidArgument)` if `total_pcm < 0`, `pcm_offset < 0`,
/// or `pcm_offset > total_pcm`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (total_pcm < 0 || pcm_offset < 0 || pcm_offset > total_pcm)
            ==> (ret matches Err(OggOpusError::InvalidArgument)),
        (total_pcm >= 0 && 0 <= pcm_offset <= total_pcm)
            ==> (ret matches Ok(v) && v == pcm_offset),
))]
pub const fn validate_seek_target(pcm_offset: i64, total_pcm: i64) -> Result<i64, OggOpusError> {
    if total_pcm < 0 || pcm_offset < 0 || pcm_offset > total_pcm {
        Err(OggOpusError::InvalidArgument)
    } else {
        Ok(pcm_offset)
    }
}

/// Resolves a global 48 kHz PCM seek offset across one or more chained [`LinkSpan`]s,
/// computing the target link, local PCM offset, target granule, and 80 ms pre-roll granule.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (links@.len() == 0 || pcm_offset < 0)
            ==> (ret matches Err(OggOpusError::InvalidArgument)),
        ret matches Ok(t) ==> (
            t.link_index < links@.len()
            && 0 <= t.local_pcm_offset
            && t.local_pcm_offset <= links@[t.link_index as int].pcm_duration
            && links@[t.link_index as int].pcm_start <= t.preroll_gp
            && t.preroll_gp <= t.target_gp
            && (t.target_gp as int) - (t.preroll_gp as int) <= PREROLL_SAMPLES as int
        ),
))]
pub fn find_link_for_pcm_offset(
    links: &[LinkSpan],
    pcm_offset: i64,
) -> Result<LinkSeekTarget, OggOpusError> {
    let n = links.len();
    if n == 0 || pcm_offset < 0 {
        return Err(OggOpusError::InvalidArgument);
    }

    let mut total_pcm: i64 = 0;
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= i <= n,
            n == links@.len(),
            n > 0,
            pcm_offset >= 0,
            total_pcm >= 0,
            forall|k: int| 0 <= k < i ==> (
                (#[trigger] links@[k]).pcm_duration >= 0 && links@[k].pcm_start >= 0
            ),
        decreases n - i,
    ))]
    while i < n {
        let link = links[i];
        if link.pcm_duration < 0 || link.pcm_start < 0 {
            return Err(OggOpusError::BadTimestamp);
        }
        if link.pcm_duration > i64::MAX - total_pcm {
            return Err(OggOpusError::BadTimestamp);
        }
        total_pcm += link.pcm_duration;
        i += 1;
    }

    let _ = validate_seek_target(pcm_offset, total_pcm)?;

    let mut acc: i64 = 0;
    let mut idx: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= idx <= n,
            n == links@.len(),
            0 <= acc <= pcm_offset <= total_pcm,
            forall|k: int| 0 <= k < n ==> (
                (#[trigger] links@[k]).pcm_duration >= 0 && links@[k].pcm_start >= 0
            ),
        decreases n - idx,
    ))]
    while idx < n {
        let link = links[idx];
        let end_128: i128 = (acc as i128) + (link.pcm_duration as i128);
        if (pcm_offset as i128) < end_128 {
            let local_pcm_offset = pcm_offset - acc;
            let target_gp_128: i128 =
                (link.pcm_start as i128) + (link.pre_skip as i128) + (local_pcm_offset as i128);
            if target_gp_128 > (i64::MAX as i128) {
                return Err(OggOpusError::BadTimestamp);
            }
            let target_gp = target_gp_128 as i64;
            let preroll_gp = compute_preroll_target(link.pcm_start, target_gp);
            return Ok(LinkSeekTarget {
                link_index: idx,
                local_pcm_offset,
                target_gp,
                preroll_gp,
            });
        }
        acc = if end_128 > (pcm_offset as i128) {
            pcm_offset
        } else {
            end_128 as i64
        };
        idx += 1;
    }

    let last_idx = n - 1;
    let last = links[last_idx];
    let local_pcm_offset = last.pcm_duration;
    let target_gp_128: i128 =
        (last.pcm_start as i128) + (last.pre_skip as i128) + (local_pcm_offset as i128);
    if target_gp_128 > (i64::MAX as i128) {
        return Err(OggOpusError::BadTimestamp);
    }
    let target_gp = target_gp_128 as i64;
    let preroll_gp = compute_preroll_target(last.pcm_start, target_gp);
    Ok(LinkSeekTarget {
        link_index: last_idx,
        local_pcm_offset,
        target_gp,
        preroll_gp,
    })
}
