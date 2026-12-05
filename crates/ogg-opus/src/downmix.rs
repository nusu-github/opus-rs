//! Pure-Rust stereo downmixing for RFC 7845 Family 0/1 Vorbis surround and RFC 8486 §4
//! Family 2/3 Ambisonics streams.

use crate::head::is_valid_ambisonics_channels;
use crate::OggOpusError;

/// Exact `libopusfile` `OP_STEREO_DOWNMIX` coefficients `(left, right)` in RFC 7845 §5.1.1.2
/// Vorbis channel order for 3..=8 channels.
const VORBIS_3CH: [(f32, f32); 3] = [
    (0.5858, 0.0000), // FL
    (0.4142, 0.4142), // FC
    (0.0000, 0.5858), // FR
];

const VORBIS_4CH: [(f32, f32); 4] = [
    (0.4226, 0.0000), // FL
    (0.0000, 0.4226), // FR
    (0.3660, 0.2114), // RL
    (0.2114, 0.3660), // RR
];

const VORBIS_5CH: [(f32, f32); 5] = [
    (0.6510, 0.0000), // FL
    (0.4600, 0.4600), // FC
    (0.0000, 0.6510), // FR
    (0.5636, 0.3254), // RL
    (0.3254, 0.5636), // RR
];

const VORBIS_6CH: [(f32, f32); 6] = [
    (0.5290, 0.0000), // FL
    (0.3741, 0.3741), // FC
    (0.0000, 0.5290), // FR
    (0.4582, 0.2645), // RL
    (0.2645, 0.4582), // RR
    (0.3741, 0.3741), // LFE
];

const VORBIS_7CH: [(f32, f32); 7] = [
    (0.4553, 0.0000), // FL
    (0.3220, 0.3220), // FC
    (0.0000, 0.4553), // FR
    (0.3943, 0.2277), // SL
    (0.2277, 0.3943), // SR
    (0.2788, 0.2788), // BC
    (0.3220, 0.3220), // LFE
];

const VORBIS_8CH: [(f32, f32); 8] = [
    (0.3886, 0.0000), // FL
    (0.2748, 0.2748), // FC
    (0.0000, 0.3886), // FR
    (0.3366, 0.1943), // SL
    (0.1943, 0.3366), // SR
    (0.3366, 0.1943), // RL
    (0.1943, 0.3366), // RR
    (0.2748, 0.2748), // LFE
];

/// Downmixes (or mono-to-stereo upmixes) interleaved `f32` audio into interleaved stereo `dst`.
///
/// - Family `0` (`1..=2` ch) and Family `1` (`1..=8` ch): exact mono-to-stereo `L == R`,
///   stereo passthrough, or `libopusfile` `OP_STEREO_DOWNMIX` Vorbis surround coefficients.
/// - Family `2` & Family `3` (RFC 8486 §4 Ambisonics): `W ± Y` stereo downmix plus
///   non-diegetic stereo pair when `j == 1`.
/// - Family `255` and any unsupported mapping family: returns `Err(OggOpusError::Unimplemented)`.
pub fn downmix_to_stereo(
    src: &[f32],
    dst: &mut [f32],
    frames: usize,
    channels: usize,
    mapping_family: u8,
) -> Result<(), OggOpusError> {
    if channels == 0 || channels > 255 {
        return Err(OggOpusError::InvalidArgument);
    }
    let required_src = frames
        .checked_mul(channels)
        .ok_or(OggOpusError::InvalidArgument)?;
    let required_dst = frames.checked_mul(2).ok_or(OggOpusError::InvalidArgument)?;
    if src.len() < required_src || dst.len() < required_dst {
        return Err(OggOpusError::InvalidArgument);
    }

    match mapping_family {
        0 => match channels {
            1 => {
                for i in 0..frames {
                    let s = src[i];
                    dst[i * 2] = s;
                    dst[i * 2 + 1] = s;
                }
                Ok(())
            }
            2 => {
                dst[..required_dst].copy_from_slice(&src[..required_dst]);
                Ok(())
            }
            _ => Err(OggOpusError::InvalidArgument),
        },
        1 => match channels {
            1 => {
                for i in 0..frames {
                    let s = src[i];
                    dst[i * 2] = s;
                    dst[i * 2 + 1] = s;
                }
                Ok(())
            }
            2 => {
                dst[..required_dst].copy_from_slice(&src[..required_dst]);
                Ok(())
            }
            3 => apply_vorbis_matrix(src, dst, frames, &VORBIS_3CH),
            4 => apply_vorbis_matrix(src, dst, frames, &VORBIS_4CH),
            5 => apply_vorbis_matrix(src, dst, frames, &VORBIS_5CH),
            6 => apply_vorbis_matrix(src, dst, frames, &VORBIS_6CH),
            7 => apply_vorbis_matrix(src, dst, frames, &VORBIS_7CH),
            8 => apply_vorbis_matrix(src, dst, frames, &VORBIS_8CH),
            _ => Err(OggOpusError::InvalidArgument),
        },
        2 | 3 => {
            if !is_valid_ambisonics_channels(channels as u8) {
                return Err(OggOpusError::InvalidArgument);
            }
            let mut order_plus_one = 1usize;
            while (order_plus_one + 1) * (order_plus_one + 1) <= channels {
                order_plus_one += 1;
            }
            let acn_count = order_plus_one * order_plus_one;
            let has_nondiegetic = channels == acn_count + 2;

            if order_plus_one == 1 {
                if !has_nondiegetic {
                    // C == 1: [W]
                    for i in 0..frames {
                        let w = src[i];
                        dst[i * 2] = w;
                        dst[i * 2 + 1] = w;
                    }
                } else {
                    // C == 3: [W, L_nd, R_nd]
                    for i in 0..frames {
                        let base = i * 3;
                        let w = src[base];
                        dst[i * 2] = 0.5 * w + 0.5 * src[base + 1];
                        dst[i * 2 + 1] = 0.5 * w + 0.5 * src[base + 2];
                    }
                }
            } else if !has_nondiegetic {
                // Order >= 1, j == 0: ACN 0 = W, ACN 1 = Y
                for i in 0..frames {
                    let base = i * channels;
                    let w = src[base];
                    let y = src[base + 1];
                    dst[i * 2] = 0.5 * (w + y);
                    dst[i * 2 + 1] = 0.5 * (w - y);
                }
            } else {
                // Order >= 1, j == 1: ACN 0 = W, ACN 1 = Y, trailing [L_nd, R_nd]
                let nd_l = channels - 2;
                let nd_r = channels - 1;
                for i in 0..frames {
                    let base = i * channels;
                    let w = src[base];
                    let y = src[base + 1];
                    dst[i * 2] = 0.25 * (w + y) + 0.5 * src[base + nd_l];
                    dst[i * 2 + 1] = 0.25 * (w - y) + 0.5 * src[base + nd_r];
                }
            }
            Ok(())
        }
        _ => Err(OggOpusError::Unimplemented),
    }
}

fn apply_vorbis_matrix<const N: usize>(
    src: &[f32],
    dst: &mut [f32],
    frames: usize,
    coeffs: &[(f32, f32); N],
) -> Result<(), OggOpusError> {
    for i in 0..frames {
        let base = i * N;
        let mut left = 0.0f32;
        let mut right = 0.0f32;
        for (c, &(cl, cr)) in coeffs.iter().enumerate() {
            let s = src[base + c];
            left += cl * s;
            right += cr * s;
        }
        dst[i * 2] = left;
        dst[i * 2 + 1] = right;
    }
    Ok(())
}
