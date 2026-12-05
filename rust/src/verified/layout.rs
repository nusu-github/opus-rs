//! Verified encoder `frame_size` duration selection (commit `677070e` / GH-491)
//! and multistream `ChannelLayout` / Ambisonics validation invariants.
//!
//! Pure safe Rust (`0` raw pointers, `0` external bodies, `0` ghost assumptions).

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
#[allow(unused_macros)]
macro_rules! verus_while {
    (while ($cond:expr) spec [$($spec:tt)*] $body:block) => {
        verus_exec_expr! {
            while $cond
                $($spec)*
            $body
        }
    };
}

#[cfg(verus_keep_ghost)]
#[allow(unused_macros)]
macro_rules! verus_loop {
    (loop spec [$($spec:tt)*] $body:block) => {
        verus_exec_expr! {
            loop
                $($spec)*
            $body
        }
    };
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OPUS_FRAMESIZE_ARG: i32 = 5000;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OPUS_FRAMESIZE_2_5_MS: i32 = 5001;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OPUS_FRAMESIZE_5_MS: i32 = 5002;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OPUS_FRAMESIZE_10_MS: i32 = 5003;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OPUS_FRAMESIZE_20_MS: i32 = 5004;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OPUS_FRAMESIZE_40_MS: i32 = 5005;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OPUS_FRAMESIZE_60_MS: i32 = 5006;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OPUS_FRAMESIZE_80_MS: i32 = 5007;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OPUS_FRAMESIZE_100_MS: i32 = 5008;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OPUS_FRAMESIZE_120_MS: i32 = 5009;

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_MULTISTREAM_CHANNELS: usize = 255;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const SILENT_CHANNEL: u8 = 255;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_AMBISONICS_CHANNELS: usize = 227;

verus! {

/// Exact RFC 6716 / libopus 9-duration predicate (2.5, 5, 10, 20, 40, 60, 80, 100, 120 ms).
pub open spec fn spec_is_valid_frame_duration(new_size: int, fs: int) -> bool {
    400 * new_size == fs
        || 200 * new_size == fs
        || 100 * new_size == fs
        || 50 * new_size == fs
        || 25 * new_size == fs
        || 50 * new_size == 3 * fs
        || 50 * new_size == 4 * fs
        || 50 * new_size == 5 * fs
        || 50 * new_size == 6 * fs
}

/// Every mapping entry in `mapping[0..nb_channels]` is either silent (`255`) or `< max_channel`.
pub open spec fn spec_mapping_entries_valid(
    mapping: Seq<u8>,
    nb_channels: int,
    max_channel: int,
) -> bool {
    forall|j: int|
        0 <= j < nb_channels ==> (
            #[trigger] mapping[j] == 255u8 || (mapping[j] as int) < max_channel
        )
}

/// Exact `validate_layout` specification matching `opus_multistream.c`.
pub open spec fn spec_layout_mapping_valid(
    nb_channels: int,
    nb_streams: int,
    nb_coupled_streams: int,
    mapping: Seq<u8>,
) -> bool {
    nb_streams + nb_coupled_streams <= 255
        && nb_channels <= mapping.len()
        && spec_mapping_entries_valid(mapping, nb_channels, nb_streams + nb_coupled_streams)
}

/// Full multistream decoder layout invariant.
pub open spec fn spec_decoder_layout_valid(
    nb_channels: int,
    nb_streams: int,
    nb_coupled_streams: int,
    mapping: Seq<u8>,
) -> bool {
    1 <= nb_channels <= 255
        && 1 <= nb_streams
        && nb_coupled_streams <= nb_streams
        && spec_layout_mapping_valid(nb_channels, nb_streams, nb_coupled_streams, mapping)
}

/// Minimum of two mathematical integers.
pub open spec fn spec_min(a: int, b: int) -> int {
    if a < b { a } else { b }
}

/// Exists an index `j` in `0..limit` whose mapping entry equals `target`.
pub open spec fn spec_has_channel_index(mapping: Seq<u8>, limit: int, target: int) -> bool {
    exists|j: int| 0 <= j < limit && (#[trigger] mapping[j] as int) == target
}

/// Stream `s` has all required mapped channel index(es) in `mapping[0..limit]`.
pub open spec fn spec_stream_covered(
    mapping: Seq<u8>,
    limit: int,
    nb_coupled_streams: int,
    s: int,
) -> bool {
    if s < nb_coupled_streams {
        spec_has_channel_index(mapping, limit, 2 * s)
            && spec_has_channel_index(mapping, limit, 2 * s + 1)
    } else {
        spec_has_channel_index(mapping, limit, s + nb_coupled_streams)
    }
}

/// Every coupled stream's left (`2*s`) and right (`2*s+1`) channels and every
/// mono stream's channel (`s + nb_coupled_streams`) appear in `mapping[0..limit]`.
pub open spec fn spec_encoder_streams_covered(
    nb_channels: int,
    nb_streams: int,
    nb_coupled_streams: int,
    mapping: Seq<u8>,
) -> bool {
    forall|s: int|
        0 <= s < nb_streams ==> #[trigger] spec_stream_covered(
            mapping,
            spec_min(nb_channels, mapping.len() as int),
            nb_coupled_streams,
            s,
        )
}

/// Proves that any `new_size > fs` (including the GH-491 overflow witness `1_073_741_864 @ 8_000`)
/// can never satisfy the exact mathematical duration predicate.
pub proof fn lemma_gh491_overflow_rejected()
    ensures
        forall|ns: int, fs: int|
            fs > 0 && ns > fs ==> !spec_is_valid_frame_duration(ns, fs),
        !spec_is_valid_frame_duration(1_073_741_864, 8_000),
{
}

/// Any valid duration for positive `fs` lies strictly within `[fs/400, 3*fs/25]` and `<= fs`.
pub proof fn lemma_valid_duration_bounds(ns: int, fs: int)
    requires
        fs > 0,
        spec_is_valid_frame_duration(ns, fs),
    ensures
        1 <= ns,
        400 * ns >= fs,
        50 * ns <= 6 * fs,
        ns <= fs,
{
}

/// Demonstrates that a half-mapped coupled stream `(ch=1, streams=1, coupled=1, mapping=[0])`
/// is accepted by the decoder layout spec and rejected by the encoder stream-coverage spec.
pub proof fn lemma_half_mapped_coupled_decoder_accepts_encoder_rejects()
    ensures
        spec_decoder_layout_valid(1, 1, 1, seq![0u8]),
        !spec_encoder_streams_covered(1, 1, 1, seq![0u8]),
{
    let m = seq![0u8];
    assert(m[0] == 0u8);
    assert(spec_min(1, m.len() as int) == 1);
    assert(!spec_has_channel_index(m, 1, 1));
    assert(!spec_stream_covered(m, spec_min(1, m.len() as int), 1, 0));
}

/// Ambisonics channel count predicate for order `k - 1` (`channels == k^2` or `k^2 + 2`).
pub open spec fn spec_is_ambisonics_order_count(channels: int, k: int) -> bool {
    1 <= k <= 15 && (channels == k * k || channels == k * k + 2)
}

} // verus!

/// Overflow-free `frame_size_select` matching upstream `xiph/opus` commit `677070e`.
///
/// Total over all `(frame_size, variable_duration, fs) : (i32, i32, i32)`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        match res {
            Some(ns) => {
                fs > 0
                    && 1 <= ns
                    && ns <= frame_size
                    && ns <= fs
                    && spec_is_valid_frame_duration(ns as int, fs as int)
                    && 400 * (ns as int) >= (fs as int)
                    && 50 * (ns as int) <= 6 * (fs as int)
            }
            None => true,
        },
        (fs <= 0 || frame_size <= 0) ==> res.is_none(),
        (variable_duration == OPUS_FRAMESIZE_ARG && fs > 0 && frame_size > fs) ==> res.is_none(),
        (variable_duration == OPUS_FRAMESIZE_ARG
            && fs > 0
            && 1 <= frame_size
            && frame_size <= fs
            && frame_size >= fs / 400
            && spec_is_valid_frame_duration(frame_size as int, fs as int))
            ==> res == Some(frame_size),
))]
pub fn frame_size_select(frame_size: i32, variable_duration: i32, fs: i32) -> Option<i32> {
    if fs <= 0 || frame_size <= 0 {
        return None;
    }
    if frame_size < fs / 400 {
        return None;
    }

    let fs64: i64 = fs as i64;
    let frame_size64: i64 = frame_size as i64;

    let new_size64: i64 = if variable_duration == OPUS_FRAMESIZE_ARG {
        frame_size64
    } else if variable_duration >= OPUS_FRAMESIZE_2_5_MS
        && variable_duration <= OPUS_FRAMESIZE_120_MS
    {
        if variable_duration <= OPUS_FRAMESIZE_40_MS {
            let base: i64 = (fs / 400) as i64;
            let scale: i64 = if variable_duration == OPUS_FRAMESIZE_2_5_MS {
                1
            } else if variable_duration == OPUS_FRAMESIZE_5_MS {
                2
            } else if variable_duration == OPUS_FRAMESIZE_10_MS {
                4
            } else if variable_duration == OPUS_FRAMESIZE_20_MS {
                8
            } else {
                16
            };
            base * scale
        } else {
            let mult: i64 = (variable_duration - OPUS_FRAMESIZE_2_5_MS - 2) as i64;
            (mult * fs64) / 50
        }
    } else {
        return None;
    };

    if new_size64 <= 0 || new_size64 > frame_size64 || new_size64 > fs64 {
        return None;
    }

    let valid = 400 * new_size64 == fs64
        || 200 * new_size64 == fs64
        || 100 * new_size64 == fs64
        || 50 * new_size64 == fs64
        || 25 * new_size64 == fs64
        || 50 * new_size64 == 3 * fs64
        || 50 * new_size64 == 4 * fs64
        || 50 * new_size64 == 5 * fs64
        || 50 * new_size64 == 6 * fs64;

    if valid {
        Some(new_size64 as i32)
    } else {
        None
    }
}

/// Validates that `nb_streams + nb_coupled_streams <= 255`, `nb_channels <= mapping.len()`,
/// and every entry in `mapping[..nb_channels]` is either `255` or `< nb_streams + nb_coupled_streams`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_layout_mapping_valid(
            nb_channels as int,
            nb_streams as int,
            nb_coupled_streams as int,
            mapping@,
        ),
))]
pub fn validate_layout_mapping(
    nb_channels: usize,
    nb_streams: usize,
    nb_coupled_streams: usize,
    mapping: &[u8],
) -> bool {
    if nb_coupled_streams > MAX_MULTISTREAM_CHANNELS
        || nb_streams > MAX_MULTISTREAM_CHANNELS - nb_coupled_streams
    {
        return false;
    }
    let max_channel: usize = nb_streams + nb_coupled_streams;
    let map_len: usize = mapping.len();
    if nb_channels > map_len {
        return false;
    }

    let mut i: usize = 0;
    verus_while! {
        while (i < nb_channels && i < map_len)
        spec [
            invariant
                0 <= i <= nb_channels,
                nb_channels <= map_len,
                map_len == mapping@.len(),
                max_channel == nb_streams + nb_coupled_streams,
                max_channel <= 255,
                spec_mapping_entries_valid(mapping@, i as int, max_channel as int),
            decreases nb_channels - i,
        ]
        {
            let value: u8 = mapping[i];
            if value != SILENT_CHANNEL && (value as usize) >= max_channel {
                proof! {
                    assert(mapping@[i as int] != 255u8 && (mapping@[i as int] as int) >= max_channel as int);
                    assert(!spec_mapping_entries_valid(mapping@, nb_channels as int, max_channel as int));
                }
                return false;
            }
            i = i + 1;
        }
    }
    true
}

/// Full multistream decoder layout validator (`build_layout` precondition).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res == spec_decoder_layout_valid(
            nb_channels as int,
            nb_streams as int,
            nb_coupled_streams as int,
            mapping@,
        ),
))]
pub fn validate_decoder_layout(
    nb_channels: usize,
    nb_streams: usize,
    nb_coupled_streams: usize,
    mapping: &[u8],
) -> bool {
    if nb_channels == 0
        || nb_channels > MAX_MULTISTREAM_CHANNELS
        || nb_streams == 0
        || nb_coupled_streams > nb_streams
        || nb_coupled_streams > MAX_MULTISTREAM_CHANNELS
        || nb_streams > MAX_MULTISTREAM_CHANNELS - nb_coupled_streams
    {
        return false;
    }
    validate_layout_mapping(nb_channels, nb_streams, nb_coupled_streams, mapping)
}

/// Searches `mapping[start..min(nb_channels, mapping.len())]` for `target`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        ({
            let limit = if nb_channels < mapping@.len() { nb_channels as int } else { mapping@.len() as int };
            match res {
                Some(idx) => {
                    start <= idx
                        && (idx as int) < limit
                        && (mapping@[idx as int] as usize) == target
                }
                None => {
                    forall|j: int|
                        (start as int) <= j < limit ==> ((#[trigger] mapping@[j]) as usize) != target
                }
            }
        }),
))]
pub fn find_mapped_channel(
    mapping: &[u8],
    nb_channels: usize,
    start: usize,
    target: usize,
) -> Option<usize> {
    let map_len: usize = mapping.len();
    let limit: usize = if nb_channels < map_len {
        nb_channels
    } else {
        map_len
    };
    if start >= limit {
        return None;
    }

    let mut i: usize = start;
    verus_while! {
        while (i < limit && i < map_len)
        spec [
            invariant
                start <= i <= limit,
                limit <= map_len,
                map_len == mapping@.len(),
                (limit as int) == if nb_channels < mapping@.len() { nb_channels as int } else { mapping@.len() as int },
                forall|j: int|
                    (start as int) <= j < (i as int) ==> ((#[trigger] mapping@[j]) as usize) != target,
            decreases limit - i,
        ]
        {
            if (mapping[i] as usize) == target {
                return Some(i);
            }
            i = i + 1;
        }
    }
    None
}

/// Ensures every stream in `0..nb_streams` has its required channel mapping(s).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        (nb_streams <= 255 && nb_coupled_streams <= 255)
            ==> res == spec_encoder_streams_covered(
                nb_channels as int,
                nb_streams as int,
                nb_coupled_streams as int,
                mapping@,
            ),
))]
pub fn validate_encoder_layout_mapping(
    nb_channels: usize,
    nb_streams: usize,
    nb_coupled_streams: usize,
    mapping: &[u8],
) -> bool {
    proof_decl! {
        let ghost map_len: int = mapping@.len() as int;
        let ghost limit: int = spec_min(nb_channels as int, map_len);
    }
    let mut stream: usize = 0;
    verus_while! {
        while (stream < nb_streams)
        spec [
            invariant
                0 <= stream <= nb_streams,
                map_len == mapping@.len(),
                limit == spec_min(nb_channels as int, mapping@.len() as int),
                (nb_streams <= 255 && nb_coupled_streams <= 255) ==> (
                    forall|s: int|
                        0 <= s < (stream as int) ==> #[trigger] spec_stream_covered(
                            mapping@,
                            spec_min(nb_channels as int, mapping@.len() as int),
                            nb_coupled_streams as int,
                            s,
                        )
                ),
            decreases nb_streams - stream,
        ]
        {
            if stream < nb_coupled_streams {
                if stream > (usize::MAX - 1) / 2 {
                    return false;
                }
                let left_target: usize = stream * 2;
                let right_target: usize = left_target + 1;
                if find_mapped_channel(mapping, nb_channels, 0, left_target).is_none() {
                    proof! {
                        if nb_streams <= 255 && nb_coupled_streams <= 255 {
                            assert(!spec_has_channel_index(mapping@, limit as int, 2 * (stream as int)));
                            assert(!spec_stream_covered(
                                mapping@,
                                spec_min(nb_channels as int, mapping@.len() as int),
                                nb_coupled_streams as int,
                                stream as int,
                            ));
                        }
                    }
                    return false;
                }
                if find_mapped_channel(mapping, nb_channels, 0, right_target).is_none() {
                    proof! {
                        if nb_streams <= 255 && nb_coupled_streams <= 255 {
                            assert(!spec_has_channel_index(mapping@, limit as int, 2 * (stream as int) + 1));
                            assert(!spec_stream_covered(
                                mapping@,
                                spec_min(nb_channels as int, mapping@.len() as int),
                                nb_coupled_streams as int,
                                stream as int,
                            ));
                        }
                    }
                    return false;
                }
            } else {
                if stream > usize::MAX - nb_coupled_streams {
                    return false;
                }
                let mono_target: usize = stream + nb_coupled_streams;
                if find_mapped_channel(mapping, nb_channels, 0, mono_target).is_none() {
                    proof! {
                        if nb_streams <= 255 && nb_coupled_streams <= 255 {
                            assert(!spec_has_channel_index(mapping@, limit as int, (stream as int) + (nb_coupled_streams as int)));
                            assert(!spec_stream_covered(
                                mapping@,
                                spec_min(nb_channels as int, mapping@.len() as int),
                                nb_coupled_streams as int,
                                stream as int,
                            ));
                        }
                    }
                    return false;
                }
            }
            stream = stream + 1;
        }
    }
    true
}

/// Full multistream encoder layout validator (`build_encoder_layout` precondition).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res <==> (
            spec_decoder_layout_valid(
                nb_channels as int,
                nb_streams as int,
                nb_coupled_streams as int,
                mapping@,
            )
            && nb_streams + nb_coupled_streams <= nb_channels
            && spec_encoder_streams_covered(
                nb_channels as int,
                nb_streams as int,
                nb_coupled_streams as int,
                mapping@,
            )
        ),
))]
pub fn validate_encoder_layout_full(
    nb_channels: usize,
    nb_streams: usize,
    nb_coupled_streams: usize,
    mapping: &[u8],
) -> bool {
    if !validate_decoder_layout(nb_channels, nb_streams, nb_coupled_streams, mapping) {
        return false;
    }
    if nb_streams + nb_coupled_streams > nb_channels {
        return false;
    }
    validate_encoder_layout_mapping(nb_channels, nb_streams, nb_coupled_streams, mapping)
}

/// Validates Ambisonics channel count (`1..=227`, `(order + 1)^2 + 2j` with `j in {0, 1}`)
/// and returns `(streams, coupled_streams)`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        match res {
            Some((streams, coupled)) => {
                1 <= channels <= MAX_AMBISONICS_CHANNELS
                    && 1 <= streams <= 226
                    && (coupled == 0 || coupled == 1)
                    && coupled <= streams
                    && streams + coupled == channels
                    && exists|k: int|
                        #[trigger] spec_is_ambisonics_order_count(channels as int, k)
            }
            None => true,
        },
        (channels == 0 || channels > MAX_AMBISONICS_CHANNELS) ==> res.is_none(),
))]
pub fn validate_ambisonics_channels(channels: usize) -> Option<(usize, usize)> {
    if channels == 0 || channels > MAX_AMBISONICS_CHANNELS {
        return None;
    }

    let mut k: usize = 1;
    verus_while! {
        while (k < 15)
        spec [
            invariant
                1 <= k <= 15,
                1 <= channels <= MAX_AMBISONICS_CHANNELS,
                k * k <= channels,
            decreases 15 - k,
        ]
        {
            let next_k: usize = k + 1;
            proof! {
                assert((next_k as int) * (next_k as int) <= 225) by (nonlinear_arith)
                    requires 2 <= (next_k as int) && (next_k as int) <= 15;
            }
            if next_k * next_k > channels {
                break;
            }
            k = next_k;
        }
    }

    proof! {
        assert(1 <= (k as int) * (k as int) && (k as int) * (k as int) <= 225) by (nonlinear_arith)
            requires 1 <= (k as int) && (k as int) <= 15;
    }
    let acn_channels: usize = k * k;
    let nondiegetic_channels: usize = channels - acn_channels;
    if nondiegetic_channels != 0 && nondiegetic_channels != 2 {
        return None;
    }

    let coupled_streams: usize = if nondiegetic_channels != 0 { 1 } else { 0 };
    let streams: usize = acn_channels + coupled_streams;
    proof! {
        assert(spec_is_ambisonics_order_count(channels as int, k as int));
    }
    Some((streams, coupled_streams))
}
