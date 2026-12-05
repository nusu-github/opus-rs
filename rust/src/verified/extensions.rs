//! Verified Opus padding extensions parser, iterator, validator, lacing encoder,
//! and sub-packet slice remapper (`ID 0..=127`, upstream commit `a136e7f`).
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
pub const MAX_FRAMES_PER_PACKET: usize = 48;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const EXT_ID_MIN_USER: u8 = 3;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const EXT_ID_LONG_MIN: u8 = 32;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const EXT_ID_MAX: u8 = 127;

#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedExtensionSpan {
    pub id: u8,
    pub frame: usize,
    pub start: usize,
    pub end: usize,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedExtensionIterState {
    pub curr_pos: usize,
    pub curr_len: usize,
    pub repeat_start: usize,
    pub repeat_len: usize,
    pub has_last_long: bool,
    pub last_long: usize,
    pub src_pos: usize,
    pub src_len: usize,
    pub trailing_short_len: usize,
    pub nb_frames: usize,
    pub frame_max: usize,
    pub curr_frame: usize,
    pub repeat_frame: usize,
    pub repeat_l: u8,
    pub invalid: bool,
}

verus! {

/// State invariant preserved by every iterator operation over `data[0..data_len]`.
pub open spec fn spec_iter_inv(st: VerifiedExtensionIterState, data_len: int) -> bool {
    st.nb_frames <= MAX_FRAMES_PER_PACKET
        && st.curr_pos <= data_len
        && st.curr_len <= data_len - st.curr_pos
        && st.repeat_start <= st.curr_pos
        && st.repeat_len <= st.curr_pos - st.repeat_start
        && st.src_pos <= st.repeat_start + st.repeat_len
        && st.src_len <= (st.repeat_start + st.repeat_len) - st.src_pos
        && (st.has_last_long ==> st.last_long <= data_len)
        && st.repeat_frame <= st.nb_frames
        && st.repeat_l <= 1u8
        && (!st.invalid ==> (st.curr_frame < st.nb_frames || st.curr_len == 0))
}

/// Lexicographic 3-tuple termination rank for arbitrary padding streams.
pub open spec fn spec_iter_rank(st: VerifiedExtensionIterState) -> (int, int, int) {
    (
        st.curr_len as int,
        if st.repeat_frame > 0 && st.repeat_frame <= st.nb_frames {
            (st.nb_frames - st.repeat_frame + 1) as int
        } else {
            0int
        },
        st.src_len as int,
    )
}

/// Strict lexicographic comparison on 3-tuple ranks.
pub open spec fn spec_rank_lt(a: (int, int, int), b: (int, int, int)) -> bool {
    a.0 < b.0
        || (a.0 == b.0 && a.1 < b.1)
        || (a.0 == b.0 && a.1 == b.1 && a.2 < b.2)
}

/// Exact recursive specification of 255-lacing decoding for long extensions (`L = 1`).
pub open spec fn spec_decode_ext_lacing(
    data: Seq<u8>,
    pos: int,
    rem: int,
) -> Option<(int, int)>
    decreases rem,
{
    if rem <= 0 || pos < 0 || pos >= data.len() {
        None
    } else {
        let lacing = data[pos] as int;
        let rem1 = rem - 1;
        if rem1 < lacing {
            None
        } else if lacing != 255 {
            Some((1, lacing))
        } else {
            match spec_decode_ext_lacing(data, pos + 1, rem1 - lacing) {
                Some((hdr, bytes)) => Some((hdr + 1, bytes + 255)),
                None => None,
            }
        }
    }
}

/// Proves that 255-lacing bytes written by `write_extension_length_lacing` decode
/// back to `(1 + ext_len / 255, ext_len)` whenever sufficient trailing bytes exist.
pub proof fn lemma_ext_lacing_roundtrip(
    data: Seq<u8>,
    pos: int,
    rem: int,
    ext_len: int,
)
    requires
        0 <= pos,
        0 <= ext_len,
        pos + (1 + ext_len / 255) + ext_len <= data.len(),
        rem >= (1 + ext_len / 255) + ext_len,
        forall|k: int| 0 <= k < ext_len / 255 ==> (#[trigger] data[pos + k]) == 255u8,
        data[pos + ext_len / 255] == (ext_len % 255) as u8,
    ensures
        spec_decode_ext_lacing(data, pos, rem) == Some((1 + ext_len / 255, ext_len)),
    decreases ext_len,
{
    let nb_ff = ext_len / 255;
    if nb_ff == 0 {
        assert(ext_len < 255);
        assert(data[pos] == ext_len as u8);
    } else {
        let rest = ext_len - 255;
        assert(rest >= 0);
        assert(rest / 255 == nb_ff - 1);
        assert(rest % 255 == ext_len % 255);
        assert(data[pos + 0] == 255u8);
        assert forall|k: int| 0 <= k < rest / 255 implies (#[trigger] data[(pos + 1) + k]) == 255u8 by {
            assert(data[pos + (k + 1)] == 255u8);
        }
        assert(data[(pos + 1) + rest / 255] == data[pos + nb_ff]);
        lemma_ext_lacing_roundtrip(data, pos + 1, rem - 1 - 255, rest);
    }
}

pub proof fn lemma_id_byte_bits(id_byte: u8)
    ensures
        (id_byte >> 1u8) <= 127u8,
        (id_byte & 1u8) <= 1u8,
        ((id_byte & 0xFEu8) >> 1u8) == (id_byte >> 1u8),
        ((id_byte & 0xFEu8) & 1u8) == 0u8,
        (id_byte > 3u8) ==> ((id_byte >> 1u8) >= 2u8),
        (id_byte > 3u8 && (id_byte >> 1u8) != 2u8) ==> ((id_byte >> 1u8) >= 3u8),
{
    assert((id_byte >> 1u8) <= 127u8) by (bit_vector);
    assert((id_byte & 1u8) <= 1u8) by (bit_vector);
    assert(((id_byte & 0xFEu8) >> 1u8) == (id_byte >> 1u8)) by (bit_vector);
    assert(((id_byte & 0xFEu8) & 1u8) == 0u8) by (bit_vector);
    assert((id_byte > 3u8) ==> ((id_byte >> 1u8) >= 2u8)) by (bit_vector);
    assert((id_byte > 3u8 && (id_byte >> 1u8) != 2u8) ==> ((id_byte >> 1u8) >= 3u8))
        by (bit_vector);
}

} // verus!

/// Skips an extension payload (after its ID byte) at `data[pos0..pos0 + len0]`.
/// Returns `Some((new_pos, new_len, header_size))` on success.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        pos0 <= data@.len(),
        len0 <= data@.len() - pos0,
    ensures
        match res {
            Some((np, nl, hdr)) => {
                pos0 <= np
                    && np <= pos0 + len0
                    && np + nl == pos0 + len0
                    && hdr <= np - pos0
            }
            None => true,
        },
))]
pub fn skip_extension_payload_verified(
    data: &[u8],
    pos0: usize,
    len0: usize,
    trailing_short_len: usize,
    id_byte: u8,
) -> Option<(usize, usize, usize)> {
    proof! {
        lemma_id_byte_bits(id_byte);
    }
    let id: u8 = id_byte >> 1u8;
    let l_flag: u8 = id_byte & 1u8;
    let data_len: usize = data.len();

    if (id == 0u8 && l_flag == 1u8) || id == 2u8 {
        return Some((pos0, len0, 0));
    }

    if id > 0u8 && id < 32u8 {
        let need: usize = l_flag as usize;
        if len0 < need {
            return None;
        }
        return Some((pos0 + need, len0 - need, 0));
    }

    if l_flag == 0u8 {
        if len0 < trailing_short_len {
            return None;
        }
        let advance: usize = len0 - trailing_short_len;
        return Some((pos0 + advance, trailing_short_len, 0));
    }

    let mut pos: usize = pos0;
    let mut rem: usize = len0;
    let mut header_size: usize = 0;
    let mut bytes: usize = 0;
    let mut done: bool = false;

    verus_while! {
        while (!done)
        spec [
            invariant
                data_len == data@.len(),
                pos0 <= data_len,
                pos0 + len0 <= data_len,
                pos0 <= pos,
                pos + rem + bytes == pos0 + len0,
                header_size == pos - pos0,
                pos + bytes <= pos0 + len0,
            decreases if done { 0int } else { (rem as int) + 1 },
        ]
        {
            if rem < 1 || pos >= data_len {
                return None;
            }
            let lacing: usize = data[pos] as usize;
            pos = pos + 1;
            header_size = header_size + 1;
            rem = rem - 1;
            if rem < lacing {
                return None;
            }
            rem = rem - lacing;
            bytes = bytes + lacing;
            if lacing != 255 {
                done = true;
            }
        }
    }

    if bytes > data_len - pos {
        return None;
    }
    let final_pos: usize = pos + bytes;
    Some((final_pos, rem, header_size))
}

/// Skips a complete extension (ID byte + length lacing + payload) at `data[pos0..pos0 + len0]`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        pos0 <= data@.len(),
        len0 <= data@.len() - pos0,
    ensures
        len0 == 0 ==> res == Some((pos0, 0usize, 0usize)),
        match res {
            Some((np, nl, hdr)) => {
                pos0 <= np
                    && np <= pos0 + len0
                    && np + nl == pos0 + len0
                    && hdr <= np - pos0
                    && (len0 > 0 ==> (pos0 < np && nl < len0 && 1 <= hdr))
            }
            None => true,
        },
))]
pub fn skip_extension_verified(
    data: &[u8],
    pos0: usize,
    len0: usize,
) -> Option<(usize, usize, usize)> {
    if len0 == 0 {
        return Some((pos0, 0, 0));
    }
    let data_len: usize = data.len();
    if pos0 >= data_len {
        return None;
    }
    let id_byte: u8 = data[pos0];
    let (np, nl, hdr) = match skip_extension_payload_verified(data, pos0 + 1, len0 - 1, 0, id_byte) {
        Some(v) => v,
        None => return None,
    };
    Some((np, nl, hdr + 1))
}

/// Initializes a verified extension iterator state.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        nb_frames <= MAX_FRAMES_PER_PACKET,
    ensures
        spec_iter_inv(ret, data_len as int),
        ret.nb_frames == nb_frames,
        ret.frame_max == nb_frames,
        ret.curr_pos == 0,
        ret.curr_len == if nb_frames == 0 { 0 } else { data_len },
))]
pub fn iter_state_new(data_len: usize, nb_frames: usize) -> VerifiedExtensionIterState {
    let init_len: usize = if nb_frames == 0 { 0 } else { data_len };
    VerifiedExtensionIterState {
        curr_pos: 0,
        curr_len: init_len,
        repeat_start: 0,
        repeat_len: 0,
        has_last_long: false,
        last_long: 0,
        src_pos: 0,
        src_len: 0,
        trailing_short_len: 0,
        nb_frames,
        frame_max: nb_frames,
        curr_frame: 0,
        repeat_frame: 0,
        repeat_l: 0,
        invalid: false,
    }
}

/// Resets iterator cursors while preserving `nb_frames` and `frame_max` (matching `src/extensions.c`).
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        old(st).nb_frames <= MAX_FRAMES_PER_PACKET,
    ensures
        spec_iter_inv(*final(st), data_len as int),
        final(st).nb_frames == old(st).nb_frames,
        final(st).frame_max == old(st).frame_max,
        !final(st).invalid,
))]
pub fn iter_state_reset(st: &mut VerifiedExtensionIterState, data_len: usize) {
    let init_len: usize = if st.nb_frames == 0 { 0 } else { data_len };
    st.curr_pos = 0;
    st.curr_len = init_len;
    st.repeat_start = 0;
    st.repeat_len = 0;
    st.has_last_long = false;
    st.last_long = 0;
    st.src_pos = 0;
    st.src_len = 0;
    st.trailing_short_len = 0;
    st.curr_frame = 0;
    st.repeat_frame = 0;
    st.repeat_l = 0;
    st.invalid = false;
}

/// Updates `frame_max` without disturbing `spec_iter_inv` or sticky `invalid`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        spec_iter_inv(*old(st), data_len as int),
    ensures
        spec_iter_inv(*final(st), data_len as int),
        final(st).frame_max == frame_max,
        final(st).invalid == old(st).invalid,
))]
pub fn iter_state_set_frame_max(
    st: &mut VerifiedExtensionIterState,
    frame_max: usize,
    data_len: usize,
) {
    let _ = data_len;
    st.frame_max = frame_max;
}

/// Advances an active repeat-the-extension (ID 2 / RTE) sequence.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        spec_iter_inv(*old(st), data@.len() as int),
        old(st).repeat_frame > 0,
        !old(st).invalid,
    ensures
        spec_iter_inv(*final(st), data@.len() as int),
        final(st).curr_len <= old(st).curr_len,
        final(st).nb_frames == old(st).nb_frames,
        final(st).frame_max == old(st).frame_max,
        match res {
            Ok(Some(span)) => {
                EXT_ID_MIN_USER <= span.id
                    && span.id <= EXT_ID_MAX
                    && span.frame < final(st).nb_frames
                    && span.frame < final(st).frame_max
                    && span.start <= span.end
                    && span.end <= data@.len()
                    && spec_rank_lt(spec_iter_rank(*final(st)), spec_iter_rank(*old(st)))
            }
            Ok(None) => {
                final(st).repeat_frame == 0
                    && !final(st).invalid
                    && spec_rank_lt(spec_iter_rank(*final(st)), spec_iter_rank(*old(st)))
            }
            Err(()) => final(st).invalid && final(st).curr_len == 0,
        },
))]
pub fn iter_next_repeat_verified(
    data: &[u8],
    st: &mut VerifiedExtensionIterState,
) -> Result<Option<VerifiedExtensionSpan>, ()> {
    let data_len: usize = data.len();

    verus_while! {
        while (st.repeat_frame < st.nb_frames)
        spec [
            invariant
                data_len == data@.len(),
                spec_iter_inv(*st, data_len as int),
                !st.invalid,
                st.repeat_frame > 0,
                old(st).repeat_frame > 0,
                old(st).repeat_frame <= old(st).nb_frames,
                st.curr_len <= old(st).curr_len,
                st.nb_frames == old(st).nb_frames,
                st.frame_max == old(st).frame_max,
                st.repeat_frame >= old(st).repeat_frame,
                st.repeat_frame == old(st).repeat_frame ==> st.src_len <= old(st).src_len,
            decreases st.nb_frames - st.repeat_frame,
        ]
        {
            verus_while! {
                while (st.src_len > 0)
                spec [
                    invariant
                        data_len == data@.len(),
                        spec_iter_inv(*st, data_len as int),
                        !st.invalid,
                        st.repeat_frame > 0,
                        st.repeat_frame < st.nb_frames,
                        old(st).repeat_frame > 0,
                        old(st).repeat_frame <= old(st).nb_frames,
                        st.curr_len <= old(st).curr_len,
                        st.nb_frames == old(st).nb_frames,
                        st.frame_max == old(st).frame_max,
                        st.repeat_frame >= old(st).repeat_frame,
                        st.repeat_frame == old(st).repeat_frame ==> st.src_len <= old(st).src_len,
                    decreases st.src_len,
                ]
                {
                    let sp: usize = st.src_pos;
                    if sp >= data_len {
                        st.invalid = true;
                        st.curr_len = 0;
                        return Err(());
                    }
                    let repeat_id_byte: u8 = data[sp];
                    proof_decl! {
                        let ghost prev_src_len = st.src_len;
                    }
                    let (new_src_pos, new_src_len, _src_hdr) =
                        match skip_extension_verified(data, st.src_pos, st.src_len) {
                            Some(v) => v,
                            None => {
                                st.invalid = true;
                                st.curr_len = 0;
                                return Err(());
                            }
                        };
                    st.src_pos = new_src_pos;
                    st.src_len = new_src_len;

                    if repeat_id_byte <= 3u8 {
                        continue;
                    }

                    let mut adjusted_id_byte: u8 = repeat_id_byte;
                    if st.repeat_l == 0u8
                        && st.repeat_frame + 1 >= st.nb_frames
                        && st.has_last_long
                        && st.src_pos == st.last_long
                    {
                        adjusted_id_byte = adjusted_id_byte & 0xFEu8;
                    }
                    proof! {
                        lemma_id_byte_bits(repeat_id_byte);
                        lemma_id_byte_bits(adjusted_id_byte);
                    }
                    let adj_id: u8 = adjusted_id_byte >> 1u8;
                    let curr_start: usize = st.curr_pos;
                    let (new_curr_pos, new_curr_len, header_size) = match skip_extension_payload_verified(
                        data,
                        st.curr_pos,
                        st.curr_len,
                        st.trailing_short_len,
                        adjusted_id_byte,
                    ) {
                        Some(v) => v,
                        None => {
                            st.invalid = true;
                            st.curr_len = 0;
                            return Err(());
                        }
                    };
                    st.curr_pos = new_curr_pos;
                    st.curr_len = new_curr_len;

                    if adj_id < EXT_ID_MIN_USER {
                        continue;
                    }
                    if st.repeat_frame >= st.frame_max {
                        continue;
                    }
                    let payload_start: usize = curr_start + header_size;
                    proof! {
                        assert(old(st).repeat_frame > 0 && old(st).repeat_frame <= old(st).nb_frames);
                        assert(st.repeat_frame > 0 && st.repeat_frame <= st.nb_frames);
                        assert(new_src_len < prev_src_len);
                        assert(st.repeat_frame == old(st).repeat_frame ==> st.src_len < old(st).src_len);
                        assert(spec_iter_rank(*st).0 <= spec_iter_rank(*old(st)).0);
                        assert(st.repeat_frame > old(st).repeat_frame ==> spec_iter_rank(*st).1 < spec_iter_rank(*old(st)).1);
                        assert(st.repeat_frame == old(st).repeat_frame ==> (
                            spec_iter_rank(*st).1 == spec_iter_rank(*old(st)).1
                                && spec_iter_rank(*st).2 < spec_iter_rank(*old(st)).2
                        ));
                        assert(spec_rank_lt(spec_iter_rank(*st), spec_iter_rank(*old(st))));
                    }
                    return Ok(Some(VerifiedExtensionSpan {
                        id: adj_id,
                        frame: st.repeat_frame,
                        start: payload_start,
                        end: st.curr_pos,
                    }));
                }
            }
            st.src_pos = st.repeat_start;
            st.src_len = st.repeat_len;
            st.repeat_frame = st.repeat_frame + 1;
        }
    }

    st.repeat_start = st.curr_pos;
    st.repeat_len = 0;
    st.src_pos = st.curr_pos;
    st.src_len = 0;
    st.has_last_long = false;
    st.last_long = 0;
    if st.repeat_l == 0u8 {
        if st.curr_frame < st.nb_frames {
            st.curr_frame = st.curr_frame + 1;
        }
        if st.curr_frame >= st.nb_frames {
            st.curr_len = 0;
        }
    }
    st.repeat_frame = 0;
    Ok(None)
}

/// Yields the next extension span (`ID 3..=127`) from an Opus padding block.
///
/// Proves termination (strict lexicographic rank decrease on every `Ok(Some(_))`),
/// bounds safety (`start <= end <= data.len()`), and `frame < nb_frames <= 48`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        spec_iter_inv(*old(st), data@.len() as int),
    ensures
        spec_iter_inv(*final(st), data@.len() as int),
        final(st).nb_frames == old(st).nb_frames,
        final(st).frame_max == old(st).frame_max,
        old(st).invalid ==> (res == Err(()) && final(st).invalid && final(st).curr_len == 0),
        match res {
            Ok(Some(span)) => {
                EXT_ID_MIN_USER <= span.id
                    && span.id <= EXT_ID_MAX
                    && span.frame < final(st).nb_frames
                    && span.frame < final(st).frame_max
                    && span.start <= span.end
                    && span.end <= data@.len()
                    && spec_rank_lt(spec_iter_rank(*final(st)), spec_iter_rank(*old(st)))
            }
            Ok(None) => true,
            Err(()) => final(st).invalid && final(st).curr_len == 0,
        },
))]
pub fn iter_next_extension_verified(
    data: &[u8],
    st: &mut VerifiedExtensionIterState,
) -> Result<Option<VerifiedExtensionSpan>, ()> {
    if st.invalid {
        st.curr_len = 0;
        return Err(());
    }

    if st.repeat_frame > 0 {
        match iter_next_repeat_verified(data, st) {
            Ok(Some(span)) => return Ok(Some(span)),
            Ok(None) => {}
            Err(()) => return Err(()),
        }
    }

    if st.curr_frame >= st.frame_max {
        return Ok(None);
    }

    let data_len: usize = data.len();

    verus_while! {
        while (st.curr_len > 0)
        spec [
            invariant
                data_len == data@.len(),
                spec_iter_inv(*st, data_len as int),
                !old(st).invalid,
                !st.invalid,
                st.repeat_frame == 0,
                st.curr_len <= old(st).curr_len,
                st.nb_frames == old(st).nb_frames,
                st.frame_max == old(st).frame_max,
            decreases st.curr_len,
        ]
        {
            let curr_data0: usize = st.curr_pos;
            if curr_data0 >= data_len {
                st.invalid = true;
                st.curr_len = 0;
                return Err(());
            }
            let id_byte: u8 = data[curr_data0];
            proof! {
                lemma_id_byte_bits(id_byte);
            }
            let id: u8 = id_byte >> 1u8;
            let l_flag: u8 = id_byte & 1u8;

            let (new_pos, new_len, header_size) =
                match skip_extension_verified(data, st.curr_pos, st.curr_len) {
                    Some(v) => v,
                    None => {
                        st.invalid = true;
                        st.curr_len = 0;
                        return Err(());
                    }
                };
            st.curr_pos = new_pos;
            st.curr_len = new_len;

            if id == 1u8 {
                if l_flag == 0u8 {
                    st.curr_frame = st.curr_frame + 1;
                } else {
                    if curr_data0 + 1 >= data_len {
                        st.invalid = true;
                        st.curr_len = 0;
                        return Err(());
                    }
                    let incr: u8 = data[curr_data0 + 1];
                    if incr == 0u8 {
                        continue;
                    }
                    st.curr_frame = st.curr_frame + (incr as usize);
                }
                if st.curr_frame >= st.nb_frames {
                    st.invalid = true;
                    st.curr_len = 0;
                    return Err(());
                }
                if st.curr_frame >= st.frame_max {
                    st.curr_len = 0;
                }
                st.repeat_start = st.curr_pos;
                st.repeat_len = 0;
                st.src_pos = st.curr_pos;
                st.src_len = 0;
                st.has_last_long = false;
                st.last_long = 0;
                st.trailing_short_len = 0;
            } else if id == 2u8 {
                st.repeat_l = l_flag;
                st.repeat_frame = st.curr_frame + 1;
                st.repeat_len = curr_data0 - st.repeat_start;
                st.src_pos = st.repeat_start;
                st.src_len = st.repeat_len;
                match iter_next_repeat_verified(data, st) {
                    Ok(Some(span)) => return Ok(Some(span)),
                    Ok(None) => {}
                    Err(()) => return Err(()),
                }
            } else if id > 2u8 {
                if id >= EXT_ID_LONG_MIN {
                    st.has_last_long = true;
                    st.last_long = st.curr_pos;
                    st.trailing_short_len = 0;
                } else {
                    if st.trailing_short_len > usize::MAX - (l_flag as usize) {
                        st.invalid = true;
                        st.curr_len = 0;
                        return Err(());
                    }
                    st.trailing_short_len = st.trailing_short_len + (l_flag as usize);
                }
                if st.curr_frame >= st.frame_max {
                    continue;
                }
                let data_start: usize = curr_data0 + header_size;
                return Ok(Some(VerifiedExtensionSpan {
                    id,
                    frame: st.curr_frame,
                    start: data_start,
                    end: st.curr_pos,
                }));
            }
        }
    }

    Ok(None)
}

/// Counts valid extensions in `data` up to EOF or the leading malformed header.
/// Guaranteed total and terminating on arbitrary byte slices.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        nb_frames <= MAX_FRAMES_PER_PACKET,
))]
pub fn count_extensions_verified(data: &[u8], nb_frames: usize) -> usize {
    let mut st: VerifiedExtensionIterState = iter_state_new(data.len(), nb_frames);
    let mut count: usize = 0;
    let mut done: bool = false;

    verus_while! {
        while (!done)
        spec [
            invariant
                spec_iter_inv(st, data@.len() as int),
                st.nb_frames == nb_frames,
            decreases
                (if done { 0int } else { 1int }),
                spec_iter_rank(st).0,
                spec_iter_rank(st).1,
                spec_iter_rank(st).2,
        ]
        {
            match iter_next_extension_verified(data, &mut st) {
                Ok(Some(_)) => {
                    if count < usize::MAX {
                        count = count + 1;
                    } else {
                        done = true;
                    }
                }
                Ok(None) | Err(()) => {
                    done = true;
                }
            }
        }
    }

    count
}

/// Counts extensions per frame into `nb_frame_exts[..nb_frames]` with statically proven
/// in-bounds frame indexing (`span.frame < nb_frames`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        nb_frames <= MAX_FRAMES_PER_PACKET,
        nb_frames <= old(nb_frame_exts)@.len(),
    ensures
        final(nb_frame_exts)@.len() == old(nb_frame_exts)@.len(),
        forall|f: int| 0 <= f < nb_frames ==> (#[trigger] final(nb_frame_exts)@[f]) >= 0,
))]
pub fn count_extensions_per_frame_verified(
    data: &[u8],
    nb_frames: usize,
    nb_frame_exts: &mut [i32],
) -> usize {
    let out_len: usize = nb_frame_exts.len();
    let mut i: usize = 0;
    verus_while! {
        while (i < nb_frames && i < out_len)
        spec [
            invariant
                0 <= i <= nb_frames,
                nb_frames <= out_len,
                out_len == nb_frame_exts@.len(),
                forall|f: int| 0 <= f < i ==> (#[trigger] nb_frame_exts@[f]) == 0i32,
            decreases nb_frames - i,
        ]
        {
            nb_frame_exts[i] = 0i32;
            i = i + 1;
        }
    }

    let mut st: VerifiedExtensionIterState = iter_state_new(data.len(), nb_frames);
    let mut count: usize = 0;
    let mut done: bool = false;

    verus_while! {
        while (!done)
        spec [
            invariant
                spec_iter_inv(st, data@.len() as int),
                st.nb_frames == nb_frames,
                nb_frames <= out_len,
                out_len == nb_frame_exts@.len(),
                forall|f: int| 0 <= f < nb_frames ==> (#[trigger] nb_frame_exts@[f]) >= 0i32,
            decreases
                (if done { 0int } else { 1int }),
                spec_iter_rank(st).0,
                spec_iter_rank(st).1,
                spec_iter_rank(st).2,
        ]
        {
            match iter_next_extension_verified(data, &mut st) {
                Ok(Some(span)) => {
                    let f: usize = span.frame;
                    if f < nb_frames && f < out_len && nb_frame_exts[f] < i32::MAX {
                        nb_frame_exts[f] = nb_frame_exts[f] + 1i32;
                    }
                    if count < usize::MAX {
                        count = count + 1;
                    } else {
                        done = true;
                    }
                }
                Ok(None) | Err(()) => {
                    done = true;
                }
            }
        }
    }

    count
}

/// Validates an extension descriptor for generation (`opus_packet_extensions_generate`).
#[cfg_attr(verus_keep_ghost, verus_spec(ok =>
    ensures
        ok <==> (
            nb_frames <= MAX_FRAMES_PER_PACKET
                && EXT_ID_MIN_USER <= id
                && id <= EXT_ID_MAX
                && 0 <= frame
                && (frame as usize) < nb_frames
                && (id < EXT_ID_LONG_MIN ==> (0 <= ext_len && ext_len <= 1))
                && (id >= EXT_ID_LONG_MIN ==> ext_len >= 0)
                && (ext_len > 0 ==> (ext_len as usize) <= data_len)
        ),
))]
pub fn validate_extension_descriptor(
    id: u8,
    frame: i32,
    ext_len: i32,
    data_len: usize,
    nb_frames: usize,
) -> bool {
    if nb_frames > MAX_FRAMES_PER_PACKET {
        return false;
    }
    if id < EXT_ID_MIN_USER || id > EXT_ID_MAX {
        return false;
    }
    if frame < 0 || (frame as usize) >= nb_frames {
        return false;
    }
    if id < EXT_ID_LONG_MIN {
        if ext_len < 0 || ext_len > 1 {
            return false;
        }
    } else if ext_len < 0 {
        return false;
    }
    if ext_len > 0 && (ext_len as usize) > data_len {
        return false;
    }
    true
}

/// Computes `(length_lacing_bytes, total_payload_bytes)` for an extension payload.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        EXT_ID_MIN_USER <= id <= EXT_ID_MAX,
    ensures
        match res {
            Some((lbytes, total)) => {
                total == lbytes + ext_len
                    && (id < EXT_ID_LONG_MIN ==> (ext_len <= 1 && lbytes == 0))
                    && (id >= EXT_ID_LONG_MIN ==> (
                        (lbytes as int) == if last { 0int } else { 1int + (ext_len as int) / 255int }
                    ))
            }
            None => true,
        },
))]
pub fn extension_payload_encoded_len(
    id: u8,
    ext_len: usize,
    last: bool,
) -> Option<(usize, usize)> {
    if id < EXT_ID_LONG_MIN {
        if ext_len > 1 {
            return None;
        }
        return Some((0, ext_len));
    }
    let length_bytes: usize = if last { 0 } else { 1 + ext_len / 255 };
    if ext_len > usize::MAX - length_bytes {
        return None;
    }
    Some((length_bytes, length_bytes + ext_len))
}

/// Writes RFC-style 255-lacing bytes for `ext_len` at `out[pos..]`, returning `pos + 1 + ext_len / 255`.
#[cfg_attr(verus_keep_ghost, verus_spec(new_pos =>
    requires
        pos + (1 + ext_len / 255) <= old(out)@.len(),
    ensures
        final(out)@.len() == old(out)@.len(),
        new_pos == pos + 1 + ext_len / 255,
        forall|k: int| 0 <= k < (ext_len / 255) as int ==> (#[trigger] final(out)@[pos as int + k]) == 255u8,
        final(out)@[pos as int + (ext_len / 255) as int] == (ext_len % 255) as u8,
        forall|j: int| 0 <= j < pos as int ==> (#[trigger] final(out)@[j]) == old(out)@[j],
        forall|j: int| new_pos as int <= j < old(out)@.len() ==> (#[trigger] final(out)@[j]) == old(out)@[j],
))]
pub fn write_extension_length_lacing(out: &mut [u8], pos: usize, ext_len: usize) -> usize {
    let nb_ff: usize = ext_len / 255;
    let out_len: usize = out.len();
    let mut i: usize = 0;
    verus_while! {
        while (i < nb_ff && pos + i < out_len)
        spec [
            invariant
                out_len == out@.len(),
                out_len == old(out)@.len(),
                nb_ff == ext_len / 255,
                pos + nb_ff + 1 <= out_len,
                0 <= i <= nb_ff,
                forall|k: int| 0 <= k < i as int ==> (#[trigger] out@[pos as int + k]) == 255u8,
                forall|j: int| 0 <= j < pos as int ==> (#[trigger] out@[j]) == old(out)@[j],
                forall|j: int| (pos + nb_ff + 1) as int <= j < out_len ==> (#[trigger] out@[j]) == old(out)@[j],
            decreases nb_ff - i,
        ]
        {
            out[pos + i] = 255u8;
            i = i + 1;
        }
    }
    let rem_byte: u8 = (ext_len % 255) as u8;
    let tail_idx: usize = pos + nb_ff;
    if tail_idx < out_len {
        out[tail_idx] = rem_byte;
    }
    tail_idx + 1
}

/// Builds cumulative per-frame extension offset table `cum[0..=nb_frames]`.
/// Returns `Err(1)` on negative counts (`BadArgument`) or `Err(2)` on overflow (`InvalidPacket`).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        nb_frames <= MAX_FRAMES_PER_PACKET,
        nb_frames <= nb_frame_exts@.len(),
    ensures
        match res {
            Ok(cum) => {
                cum@[0] == 0
                    && forall|f: int|
                        0 <= f < nb_frames ==> (
                            (#[trigger] nb_frame_exts@[f]) >= 0
                                && cum@[f] <= cum@[f + 1]
                                && cum@[f + 1] - cum@[f] == nb_frame_exts@[f] as usize
                        )
            }
            Err(_) => true,
        },
))]
pub fn build_frame_ext_offsets(
    nb_frame_exts: &[i32],
    nb_frames: usize,
) -> Result<[usize; 49], u8> {
    let mut cum: [usize; 49] = [0usize; 49];
    let in_len: usize = nb_frame_exts.len();
    let mut total: usize = 0;
    let mut f: usize = 0;

    verus_while! {
        while (f < nb_frames && f < MAX_FRAMES_PER_PACKET && f < in_len)
        spec [
            invariant
                in_len == nb_frame_exts@.len(),
                nb_frames <= MAX_FRAMES_PER_PACKET,
                nb_frames <= in_len,
                0 <= f <= nb_frames,
                cum@[0] == 0,
                cum@[f as int] == total,
                forall|j: int|
                    0 <= j < f as int ==> (
                        (#[trigger] nb_frame_exts@[j]) >= 0
                            && cum@[j] <= cum@[j + 1]
                            && cum@[j + 1] - cum@[j] == nb_frame_exts@[j] as usize
                    ),
            decreases nb_frames - f,
        ]
        {
            let val: i32 = nb_frame_exts[f];
            if val < 0 {
                return Err(1u8);
            }
            let c: usize = val as usize;
            if c > usize::MAX - total {
                return Err(2u8);
            }
            let next_total: usize = total + c;
            cum[f + 1] = next_total;
            total = next_total;
            f = f + 1;
        }
    }

    Ok(cum)
}

/// Upstream `a136e7f`: checks whether a stored packet spanning
/// `[pkt_start_frame, pkt_start_frame + pkt_nb_frames)` overlaps `[slice_begin, slice_end)`.
#[cfg_attr(verus_keep_ghost, verus_spec(overlaps =>
    requires
        pkt_start_frame + pkt_nb_frames <= MAX_FRAMES_PER_PACKET,
        slice_begin < slice_end,
        slice_end <= MAX_FRAMES_PER_PACKET,
    ensures
        overlaps <==> (
            pkt_nb_frames > 0
                && pkt_start_frame < slice_end
                && pkt_start_frame + pkt_nb_frames > slice_begin
        ),
))]
pub fn packet_overlaps_slice(
    pkt_start_frame: usize,
    pkt_nb_frames: usize,
    slice_begin: usize,
    slice_end: usize,
) -> bool {
    pkt_nb_frames > 0
        && pkt_start_frame < slice_end
        && pkt_start_frame + pkt_nb_frames > slice_begin
}

/// Upstream `a136e7f`: remaps an extension's frame index from a stored multi-frame packet
/// into the output sub-packet range `[slice_begin, slice_end)`.
/// Proves `0 <= new_frame < slice_end - slice_begin <= 48` (zero underflow, zero OOB).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        pkt_start_frame + pkt_nb_frames <= MAX_FRAMES_PER_PACKET,
        ext_frame < pkt_nb_frames,
        slice_begin < slice_end,
        slice_end <= MAX_FRAMES_PER_PACKET,
    ensures
        match res {
            Some(new_frame) => {
                slice_begin <= pkt_start_frame + ext_frame
                    && pkt_start_frame + ext_frame < slice_end
                    && new_frame < slice_end - slice_begin
                    && slice_end - slice_begin <= MAX_FRAMES_PER_PACKET
                    && slice_begin + new_frame == pkt_start_frame + ext_frame
            }
            None => {
                pkt_start_frame + ext_frame < slice_begin
                    || pkt_start_frame + ext_frame >= slice_end
            }
        },
))]
pub fn remap_extension_frame_for_slice(
    pkt_start_frame: usize,
    pkt_nb_frames: usize,
    ext_frame: usize,
    slice_begin: usize,
    slice_end: usize,
) -> Option<usize> {
    let _ = pkt_nb_frames;
    let abs_frame: usize = pkt_start_frame + ext_frame;
    if abs_frame >= slice_begin && abs_frame < slice_end {
        Some(abs_frame - slice_begin)
    } else {
        None
    }
}
