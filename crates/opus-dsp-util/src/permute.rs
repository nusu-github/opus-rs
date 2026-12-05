//! Channel permutation matrices for WAV/FLAC/AIFF <-> Vorbis/Opus Family 1
//! with Verus Q1 bijection proofs (bounds, left/right inverse, injectivity, surjectivity).

use crate::DspUtilError;

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
verus! {

/// Forward WAV/FLAC -> Vorbis/Opus Family 1 channel permutation specification (`1..=8` channels).
///
/// Meaning: `vorbis[i] = wav[spec_wav_fwd(channels, i)]`.
pub open spec fn spec_wav_fwd(channels: int, i: int) -> int {
    if channels == 1 {
        0
    } else if channels == 2 {
        i
    } else if channels == 3 {
        if i == 0 { 0 } else if i == 1 { 2 } else { 1 }
    } else if channels == 4 {
        i
    } else if channels == 5 {
        if i == 0 { 0 } else if i == 1 { 2 } else if i == 2 { 1 } else { i }
    } else if channels == 6 {
        if i == 0 { 0 }
        else if i == 1 { 2 }
        else if i == 2 { 1 }
        else if i == 3 { 4 }
        else if i == 4 { 5 }
        else { 3 }
    } else if channels == 7 {
        if i == 0 { 0 }
        else if i == 1 { 2 }
        else if i == 2 { 1 }
        else if i == 3 { 5 }
        else if i == 4 { 6 }
        else if i == 5 { 4 }
        else { 3 }
    } else {
        // channels == 8
        if i == 0 { 0 }
        else if i == 1 { 2 }
        else if i == 2 { 1 }
        else if i == 3 { 6 }
        else if i == 4 { 7 }
        else if i == 5 { 4 }
        else if i == 6 { 5 }
        else { 3 }
    }
}

/// Inverse Vorbis/Opus Family 1 -> WAV/FLAC channel permutation specification (`1..=8` channels).
///
/// Meaning: `wav[i] = vorbis[spec_wav_inv(channels, i)]`.
pub open spec fn spec_wav_inv(channels: int, i: int) -> int {
    if channels == 1 {
        0
    } else if channels == 2 {
        i
    } else if channels == 3 {
        if i == 0 { 0 } else if i == 1 { 2 } else { 1 }
    } else if channels == 4 {
        i
    } else if channels == 5 {
        if i == 0 { 0 } else if i == 1 { 2 } else if i == 2 { 1 } else { i }
    } else if channels == 6 {
        if i == 0 { 0 }
        else if i == 1 { 2 }
        else if i == 2 { 1 }
        else if i == 3 { 5 }
        else if i == 4 { 3 }
        else { 4 }
    } else if channels == 7 {
        if i == 0 { 0 }
        else if i == 1 { 2 }
        else if i == 2 { 1 }
        else if i == 3 { 6 }
        else if i == 4 { 5 }
        else if i == 5 { 3 }
        else { 4 }
    } else {
        // channels == 8
        if i == 0 { 0 }
        else if i == 1 { 2 }
        else if i == 2 { 1 }
        else if i == 3 { 7 }
        else if i == 4 { 5 }
        else if i == 5 { 6 }
        else if i == 6 { 3 }
        else { 4 }
    }
}

/// Forward AIFF -> Vorbis/Opus Family 1 channel permutation specification (`1..=6` channels).
pub open spec fn spec_aiff_fwd(channels: int, i: int) -> int {
    if channels == 1 {
        0
    } else if channels == 2 {
        i
    } else if channels == 3 {
        if i == 0 { 0 } else if i == 1 { 2 } else { 1 }
    } else if channels == 4 {
        i
    } else if channels == 5 {
        if i == 0 { 0 } else if i == 1 { 2 } else if i == 2 { 1 } else { i }
    } else {
        // channels == 6
        i
    }
}

/// Both forward and inverse WAV permutation indices stay strictly in `0..ch`.
pub proof fn lemma_wav_permute_bounds(ch: int, i: int)
    requires
        1 <= ch <= 8,
        0 <= i < ch,
    ensures
        0 <= spec_wav_fwd(ch, i) < ch,
        0 <= spec_wav_inv(ch, i) < ch,
{
}

/// Forward and inverse WAV permutations are mutual two-sided inverses for all `1..=8` channels.
pub proof fn lemma_wav_permute_bijection(ch: int, i: int)
    requires
        1 <= ch <= 8,
        0 <= i < ch,
    ensures
        spec_wav_inv(ch, spec_wav_fwd(ch, i)) == i,
        spec_wav_fwd(ch, spec_wav_inv(ch, i)) == i,
{
}

/// Both forward and inverse WAV permutations are injective on `0..ch`.
pub proof fn lemma_wav_permute_injective(ch: int, i: int, j: int)
    requires
        1 <= ch <= 8,
        0 <= i < ch,
        0 <= j < ch,
    ensures
        (spec_wav_fwd(ch, i) == spec_wav_fwd(ch, j)) ==> (i == j),
        (spec_wav_inv(ch, i) == spec_wav_inv(ch, j)) ==> (i == j),
{
    lemma_wav_permute_bijection(ch, i);
    lemma_wav_permute_bijection(ch, j);
}

/// Both forward and inverse WAV permutations are surjective onto `0..ch`.
pub proof fn lemma_wav_permute_surjective(ch: int, y: int)
    requires
        1 <= ch <= 8,
        0 <= y < ch,
    ensures
        exists|x: int| 0 <= x < ch && spec_wav_fwd(ch, x) == y,
        exists|x: int| 0 <= x < ch && spec_wav_inv(ch, x) == y,
{
    lemma_wav_permute_bounds(ch, y);
    lemma_wav_permute_bijection(ch, y);
    let x_fwd = spec_wav_inv(ch, y);
    assert(0 <= x_fwd < ch && spec_wav_fwd(ch, x_fwd) == y);
    let x_inv = spec_wav_fwd(ch, y);
    assert(0 <= x_inv < ch && spec_wav_inv(ch, x_inv) == y);
}

/// AIFF forward permutation is an involution and stays strictly in `0..ch` for `1..=6` channels.
pub proof fn lemma_aiff_permute_bijection(ch: int, i: int)
    requires
        1 <= ch <= 6,
        0 <= i < ch,
    ensures
        0 <= spec_aiff_fwd(ch, i) < ch,
        spec_aiff_fwd(ch, spec_aiff_fwd(ch, i)) == i,
{
}

} // verus!

#[cfg_attr(verus_keep_ghost, verus_verify)]
const WAV_PERM_1: [usize; 1] = [0];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const WAV_PERM_2: [usize; 2] = [0, 1];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const WAV_PERM_3: [usize; 3] = [0, 2, 1];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const WAV_PERM_4: [usize; 4] = [0, 1, 2, 3];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const WAV_PERM_5: [usize; 5] = [0, 2, 1, 3, 4];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const WAV_PERM_6: [usize; 6] = [0, 2, 1, 4, 5, 3];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const WAV_PERM_7: [usize; 7] = [0, 2, 1, 5, 6, 4, 3];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const WAV_PERM_8: [usize; 8] = [0, 2, 1, 6, 7, 4, 5, 3];

#[cfg_attr(verus_keep_ghost, verus_verify)]
const WAV_INV_1: [usize; 1] = [0];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const WAV_INV_2: [usize; 2] = [0, 1];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const WAV_INV_3: [usize; 3] = [0, 2, 1];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const WAV_INV_4: [usize; 4] = [0, 1, 2, 3];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const WAV_INV_5: [usize; 5] = [0, 2, 1, 3, 4];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const WAV_INV_6: [usize; 6] = [0, 2, 1, 5, 3, 4];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const WAV_INV_7: [usize; 7] = [0, 2, 1, 6, 5, 3, 4];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const WAV_INV_8: [usize; 8] = [0, 2, 1, 7, 5, 6, 3, 4];

#[cfg_attr(verus_keep_ghost, verus_verify)]
const AIFF_PERM_1: [usize; 1] = [0];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const AIFF_PERM_2: [usize; 2] = [0, 1];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const AIFF_PERM_3: [usize; 3] = [0, 2, 1];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const AIFF_PERM_4: [usize; 4] = [0, 1, 2, 3];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const AIFF_PERM_5: [usize; 5] = [0, 2, 1, 3, 4];
#[cfg_attr(verus_keep_ghost, verus_verify)]
const AIFF_PERM_6: [usize; 6] = [0, 1, 2, 3, 4, 5];

/// Returns the forward WAV/FLAC -> Vorbis/Opus Family 1 channel permutation table for `1..=8` channels.
///
/// Mapping convention: `vorbis[i] = wav[perm[i]]`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (channels < 1 || channels > 8) ==> (ret matches Err(DspUtilError::InvalidChannels(c)) && c == channels),
        (1 <= channels <= 8) ==> (
            ret matches Ok(s)
            && s@.len() == channels as int
            && forall|i: int| 0 <= i < channels as int ==> (
                (#[trigger] s@[i]) == spec_wav_fwd(channels as int, i)
                && s@[i] < channels
            )
        ),
))]
pub fn wav_permute_matrix(channels: usize) -> Result<&'static [usize], DspUtilError> {
    match channels {
        1 => Ok(&WAV_PERM_1),
        2 => Ok(&WAV_PERM_2),
        3 => Ok(&WAV_PERM_3),
        4 => Ok(&WAV_PERM_4),
        5 => Ok(&WAV_PERM_5),
        6 => Ok(&WAV_PERM_6),
        7 => Ok(&WAV_PERM_7),
        8 => Ok(&WAV_PERM_8),
        _ => Err(DspUtilError::InvalidChannels(channels)),
    }
}

/// Returns the inverse Vorbis/Opus Family 1 -> WAV/FLAC channel permutation table for `1..=8` channels.
///
/// Mapping convention: `wav[i] = vorbis[inv[i]]`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (channels < 1 || channels > 8) ==> (ret matches Err(DspUtilError::InvalidChannels(c)) && c == channels),
        (1 <= channels <= 8) ==> (
            ret matches Ok(s)
            && s@.len() == channels as int
            && forall|i: int| 0 <= i < channels as int ==> (
                (#[trigger] s@[i]) == spec_wav_inv(channels as int, i)
                && s@[i] < channels
            )
        ),
))]
pub fn wav_permute_inverse(channels: usize) -> Result<&'static [usize], DspUtilError> {
    match channels {
        1 => Ok(&WAV_INV_1),
        2 => Ok(&WAV_INV_2),
        3 => Ok(&WAV_INV_3),
        4 => Ok(&WAV_INV_4),
        5 => Ok(&WAV_INV_5),
        6 => Ok(&WAV_INV_6),
        7 => Ok(&WAV_INV_7),
        8 => Ok(&WAV_INV_8),
        _ => Err(DspUtilError::InvalidChannels(channels)),
    }
}

/// Scalar lookup of the forward WAV/FLAC -> Vorbis permutation index `fwd[channels][i]`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (channels < 1 || channels > 8 || i >= channels) ==> (ret matches Err(DspUtilError::InvalidChannels(c)) && c == channels),
        (1 <= channels <= 8 && i < channels) ==> (
            ret matches Ok(v)
            && v as int == spec_wav_fwd(channels as int, i as int)
            && v < channels
        ),
))]
#[allow(clippy::manual_range_contains)]
pub fn wav_permute_index(channels: usize, i: usize) -> Result<usize, DspUtilError> {
    if channels < 1 || channels > 8 || i >= channels {
        return Err(DspUtilError::InvalidChannels(channels));
    }
    let v = match (channels, i) {
        (1, 0) => 0,
        (2, 0) => 0,
        (2, 1) => 1,
        (3, 0) => 0,
        (3, 1) => 2,
        (3, 2) => 1,
        (4, 0) => 0,
        (4, 1) => 1,
        (4, 2) => 2,
        (4, 3) => 3,
        (5, 0) => 0,
        (5, 1) => 2,
        (5, 2) => 1,
        (5, 3) => 3,
        (5, 4) => 4,
        (6, 0) => 0,
        (6, 1) => 2,
        (6, 2) => 1,
        (6, 3) => 4,
        (6, 4) => 5,
        (6, 5) => 3,
        (7, 0) => 0,
        (7, 1) => 2,
        (7, 2) => 1,
        (7, 3) => 5,
        (7, 4) => 6,
        (7, 5) => 4,
        (7, 6) => 3,
        (8, 0) => 0,
        (8, 1) => 2,
        (8, 2) => 1,
        (8, 3) => 6,
        (8, 4) => 7,
        (8, 5) => 4,
        (8, 6) => 5,
        _ => 3,
    };
    Ok(v)
}

/// Scalar lookup of the inverse Vorbis -> WAV permutation index `inv[channels][i]`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (channels < 1 || channels > 8 || i >= channels) ==> (ret matches Err(DspUtilError::InvalidChannels(c)) && c == channels),
        (1 <= channels <= 8 && i < channels) ==> (
            ret matches Ok(v)
            && v as int == spec_wav_inv(channels as int, i as int)
            && v < channels
        ),
))]
#[allow(clippy::manual_range_contains)]
pub fn wav_permute_inv_index(channels: usize, i: usize) -> Result<usize, DspUtilError> {
    if channels < 1 || channels > 8 || i >= channels {
        return Err(DspUtilError::InvalidChannels(channels));
    }
    let v = match (channels, i) {
        (1, 0) => 0,
        (2, 0) => 0,
        (2, 1) => 1,
        (3, 0) => 0,
        (3, 1) => 2,
        (3, 2) => 1,
        (4, 0) => 0,
        (4, 1) => 1,
        (4, 2) => 2,
        (4, 3) => 3,
        (5, 0) => 0,
        (5, 1) => 2,
        (5, 2) => 1,
        (5, 3) => 3,
        (5, 4) => 4,
        (6, 0) => 0,
        (6, 1) => 2,
        (6, 2) => 1,
        (6, 3) => 5,
        (6, 4) => 3,
        (6, 5) => 4,
        (7, 0) => 0,
        (7, 1) => 2,
        (7, 2) => 1,
        (7, 3) => 6,
        (7, 4) => 5,
        (7, 5) => 3,
        (7, 6) => 4,
        (8, 0) => 0,
        (8, 1) => 2,
        (8, 2) => 1,
        (8, 3) => 7,
        (8, 4) => 5,
        (8, 5) => 6,
        (8, 6) => 3,
        _ => 4,
    };
    Ok(v)
}

/// Returns the forward AIFF -> Vorbis/Opus Family 1 channel permutation table for `1..=6` channels.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (channels < 1 || channels > 6) ==> (ret matches Err(DspUtilError::InvalidChannels(c)) && c == channels),
        (1 <= channels <= 6) ==> (
            ret matches Ok(s)
            && s@.len() == channels as int
            && forall|i: int| 0 <= i < channels as int ==> (
                (#[trigger] s@[i]) == spec_aiff_fwd(channels as int, i)
                && s@[i] < channels
            )
        ),
))]
pub fn aiff_permute_matrix(channels: usize) -> Result<&'static [usize], DspUtilError> {
    match channels {
        1 => Ok(&AIFF_PERM_1),
        2 => Ok(&AIFF_PERM_2),
        3 => Ok(&AIFF_PERM_3),
        4 => Ok(&AIFF_PERM_4),
        5 => Ok(&AIFF_PERM_5),
        6 => Ok(&AIFF_PERM_6),
        _ => Err(DspUtilError::InvalidChannels(channels)),
    }
}

/// Reorders an Opus Family 1 `stream_map` from Vorbis channel order into WAV channel order
/// (`new_stream_map[fwd[i]] = old_stream_map[i]`, matching `opus-tools/src/wav_io.c:adjust_wav_mapping`).
///
/// Leaves `stream_map` unchanged if `mapping_family != 1`, `channels == 0`, `channels > 8`,
/// or `stream_map.len() < channels`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    ensures
        final(stream_map)@.len() == old(stream_map)@.len(),
        (mapping_family != 1 || channels < 1 || channels > 8 || old(stream_map)@.len() < channels as int)
            ==> final(stream_map)@ =~= old(stream_map)@,
        (mapping_family == 1 && 1 <= channels <= 8 && old(stream_map)@.len() >= channels as int) ==> (
            (forall|i: int| 0 <= i < channels as int ==>
                (#[trigger] final(stream_map)@[i]) == old(stream_map)@[spec_wav_inv(channels as int, i)])
            && (forall|i: int| channels as int <= i < final(stream_map)@.len() ==>
                (#[trigger] final(stream_map)@[i]) == old(stream_map)@[i])
        ),
))]
#[allow(clippy::manual_range_contains)]
pub fn adjust_wav_mapping(mapping_family: u8, channels: usize, stream_map: &mut [u8]) {
    if mapping_family != 1 || channels < 1 || channels > 8 || stream_map.len() < channels {
        return;
    }
    let bound = if channels <= 8 && channels <= stream_map.len() {
        channels
    } else {
        0
    };
    let mut new_map: [u8; 8] = [0u8; 8];
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            bound == channels,
            1 <= bound <= 8,
            bound <= stream_map@.len(),
            stream_map@ =~= old(stream_map)@,
            0 <= i <= bound,
            forall|k: int| 0 <= k < i as int ==>
                new_map@[spec_wav_fwd(bound as int, k)] == (#[trigger] old(stream_map)@[k]),
        decreases bound - i,
    ))]
    while i < bound {
        let val = stream_map[i];
        if let Ok(dst) = wav_permute_index(bound, i) {
            if dst < 8 {
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(forall|k: int| 0 <= k < i as int ==> spec_wav_fwd(bound as int, k) != dst as int) by {
                        assert forall|k: int| 0 <= k < i as int implies spec_wav_fwd(bound as int, k) != dst as int by {
                            lemma_wav_permute_injective(bound as int, k, i as int);
                        }
                    };
                }
                new_map[dst] = val;
            }
        }
        i += 1;
    }

    let mut j: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            bound == channels,
            1 <= bound <= 8,
            bound <= stream_map@.len(),
            stream_map@.len() == old(stream_map)@.len(),
            0 <= j <= bound,
            forall|k: int| 0 <= k < bound as int ==>
                new_map@[spec_wav_fwd(bound as int, k)] == (#[trigger] old(stream_map)@[k]),
            forall|m: int| 0 <= m < j as int ==>
                (#[trigger] stream_map@[m]) == old(stream_map)@[spec_wav_inv(bound as int, m)],
            forall|m: int| bound as int <= m < stream_map@.len() ==>
                (#[trigger] stream_map@[m]) == old(stream_map)@[m],
        decreases bound - j,
    ))]
    while j < bound {
        #[cfg(verus_keep_ghost)]
        proof! {
            let inv_j = spec_wav_inv(bound as int, j as int);
            lemma_wav_permute_bounds(bound as int, j as int);
            lemma_wav_permute_bijection(bound as int, j as int);
            assert(0 <= inv_j < bound as int);
            assert(spec_wav_fwd(bound as int, inv_j) == j as int);
            assert(new_map@[j as int] == old(stream_map)@[inv_j]);
        }
        stream_map[j] = new_map[j];
        j += 1;
    }
}

/// Permutes interleaved PCM samples from WAV/FLAC order into Vorbis/Opus Family 1 order.
///
/// For `channels > 8`, copies samples unchanged (identity). Returns the number of frames processed.
#[cfg(not(verus_keep_ghost))]
pub fn permute_wav_to_vorbis_interleaved(
    channels: usize,
    input: &[f32],
    output: &mut [f32],
) -> Result<usize, DspUtilError> {
    if channels == 0 || channels > 255 {
        return Err(DspUtilError::InvalidChannels(channels));
    }
    if !input.len().is_multiple_of(channels) || output.len() < input.len() {
        return Err(DspUtilError::MalformedHeader);
    }
    let frames = input.len() / channels;
    if channels > 8 || channels == 1 || channels == 2 || channels == 4 {
        output[..input.len()].copy_from_slice(input);
        return Ok(frames);
    }
    let perm = wav_permute_matrix(channels)?;
    for f in 0..frames {
        let base = f * channels;
        for (dst_c, &src_c) in perm.iter().enumerate() {
            output[base + dst_c] = input[base + src_c];
        }
    }
    Ok(frames)
}

/// Permutes interleaved PCM samples from Vorbis/Opus Family 1 order into WAV/FLAC order.
///
/// For `channels > 8`, copies samples unchanged (identity). Returns the number of frames processed.
#[cfg(not(verus_keep_ghost))]
pub fn permute_vorbis_to_wav_interleaved(
    channels: usize,
    input: &[f32],
    output: &mut [f32],
) -> Result<usize, DspUtilError> {
    if channels == 0 || channels > 255 {
        return Err(DspUtilError::InvalidChannels(channels));
    }
    if !input.len().is_multiple_of(channels) || output.len() < input.len() {
        return Err(DspUtilError::MalformedHeader);
    }
    let frames = input.len() / channels;
    if channels > 8 || channels == 1 || channels == 2 || channels == 4 {
        output[..input.len()].copy_from_slice(input);
        return Ok(frames);
    }
    let inv = wav_permute_inverse(channels)?;
    for f in 0..frames {
        let base = f * channels;
        for (dst_c, &src_c) in inv.iter().enumerate() {
            output[base + dst_c] = input[base + src_c];
        }
    }
    Ok(frames)
}

/// Permutes interleaved PCM samples from AIFF order into Vorbis/Opus Family 1 order.
///
/// For `channels > 6`, copies samples unchanged (identity). Returns the number of frames processed.
#[cfg(not(verus_keep_ghost))]
pub fn permute_aiff_to_vorbis_interleaved(
    channels: usize,
    input: &[f32],
    output: &mut [f32],
) -> Result<usize, DspUtilError> {
    if channels == 0 || channels > 255 {
        return Err(DspUtilError::InvalidChannels(channels));
    }
    if !input.len().is_multiple_of(channels) || output.len() < input.len() {
        return Err(DspUtilError::MalformedHeader);
    }
    let frames = input.len() / channels;
    if channels > 6 || channels == 1 || channels == 2 || channels == 4 || channels == 6 {
        output[..input.len()].copy_from_slice(input);
        return Ok(frames);
    }
    let perm = aiff_permute_matrix(channels)?;
    for f in 0..frames {
        let base = f * channels;
        for (dst_c, &src_c) in perm.iter().enumerate() {
            output[base + dst_c] = input[base + src_c];
        }
    }
    Ok(frames)
}

/// In-place permutation of interleaved PCM frames from WAV/FLAC order into Vorbis order.
#[cfg(not(verus_keep_ghost))]
pub(crate) fn permute_wav_to_vorbis_in_place(channels: usize, samples: &mut [f32]) {
    if !(3..=8).contains(&channels) || channels == 4 {
        return;
    }
    if let Ok(perm) = wav_permute_matrix(channels) {
        let mut tmp = [0.0f32; 8];
        for frame in samples.chunks_exact_mut(channels) {
            tmp[..channels].copy_from_slice(frame);
            for (dst_c, &src_c) in perm.iter().enumerate() {
                frame[dst_c] = tmp[src_c];
            }
        }
    }
}

/// In-place permutation of interleaved PCM frames from Vorbis order into WAV order.
#[cfg(not(verus_keep_ghost))]
pub(crate) fn permute_vorbis_to_wav_in_place(channels: usize, samples: &mut [f32]) {
    if !(3..=8).contains(&channels) || channels == 4 {
        return;
    }
    if let Ok(inv) = wav_permute_inverse(channels) {
        let mut tmp = [0.0f32; 8];
        for frame in samples.chunks_exact_mut(channels) {
            tmp[..channels].copy_from_slice(frame);
            for (dst_c, &src_c) in inv.iter().enumerate() {
                frame[dst_c] = tmp[src_c];
            }
        }
    }
}

/// In-place permutation of interleaved PCM frames from AIFF order into Vorbis order.
#[cfg(not(verus_keep_ghost))]
pub(crate) fn permute_aiff_to_vorbis_in_place(channels: usize, samples: &mut [f32]) {
    if channels != 3 && channels != 5 {
        return;
    }
    if let Ok(perm) = aiff_permute_matrix(channels) {
        let mut tmp = [0.0f32; 6];
        for frame in samples.chunks_exact_mut(channels) {
            tmp[..channels].copy_from_slice(frame);
            for (dst_c, &src_c) in perm.iter().enumerate() {
                frame[dst_c] = tmp[src_c];
            }
        }
    }
}
