//! Verus Q1 verified EBU R128 Q7.8 saturating arithmetic and ReplayGain -> R128 tag conversion.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Saturates a signed 64-bit Q7.8 gain value strictly into `i16` (`-32768..=32767`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (val < -32768i64) ==> ret == -32768i16,
        (val > 32767i64) ==> ret == 32767i16,
        (-32768i64 <= val <= 32767i64) ==> (ret as i64) == val,
))]
pub fn clamp_q78_i64(val: i64) -> i16 {
    if val < -32768i64 {
        -32768i16
    } else if val > 32767i64 {
        32767i16
    } else {
        val as i16
    }
}

/// Converts a ReplayGain Q7.8 value (`gain_q8`) relative to `ref_lufs_q8` (e.g. `-18 * 256 = -4608`
/// for 89 dB SPL) into an EBU R128 (-23 LUFS = `-5888` Q7.8) saturating `i16` Q7.8 gain.
///
/// Uses overflow-free `i64` arithmetic so extreme values saturate cleanly instead of wrapping.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ({
            let shifted: int = (gain_q8 as int) + (-5888int - (ref_lufs_q8 as int));
            (shifted < -32768int ==> ret == -32768i16)
                && (shifted > 32767int ==> ret == 32767i16)
                && (-32768int <= shifted <= 32767int ==> (ret as int) == shifted)
        }),
))]
pub fn replaygain_q8_to_r128_q78(gain_q8: i32, ref_lufs_q8: i32) -> i16 {
    let shifted: i64 = (gain_q8 as i64) + (-5888i64 - (ref_lufs_q8 as i64));
    clamp_q78_i64(shifted)
}

/// Result of converting ReplayGain Vorbis comments into Opus EBU R128 header & comment gains.
#[cfg(not(verus_keep_ghost))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReplayGainConversion {
    /// Gain to store in `OpusHead.output_gain` (Q7.8, saturating `i16`).
    pub header_gain: i16,
    /// Optional `R128_TRACK_GAIN` Vorbis comment delta (relative to `header_gain`, Q7.8).
    pub r128_track_gain: Option<i16>,
    /// Optional `R128_ALBUM_GAIN` Vorbis comment delta (relative to `header_gain`, Q7.8).
    pub r128_album_gain: Option<i16>,
}

#[cfg(not(verus_keep_ghost))]
impl ReplayGainConversion {
    /// Formats a Q7.8 gain integer for `R128_TRACK_GAIN` / `R128_ALBUM_GAIN` comments
    /// (RFC 7845 §5.2: strict ASCII decimal integer with NO leading `'+'`).
    pub fn format_r128_value(val: i16) -> String {
        format!("{val}")
    }
}

/// Parses a ReplayGain dB or LUFS string (e.g. `"-6.00 dB"`, `"+200.0 dB"`, `"89.0 dB"`).
///
/// Returns `None` on malformed or non-finite values without panicking.
#[cfg(not(verus_keep_ghost))]
pub fn parse_replaygain_db(value: &str) -> Option<f64> {
    let s = value.trim();
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    let mut i = 0usize;
    if bytes[i] == b'+' || bytes[i] == b'-' {
        i += 1;
    }
    let num_start = i;
    let mut saw_digit = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        saw_digit = true;
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            saw_digit = true;
            i += 1;
        }
    }
    if !saw_digit {
        return None;
    }
    // Optional scientific notation exponent (e.g., 1e-2)
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        let exp_pos = i;
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let exp_digits_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_digits_start {
            // Not a valid exponent, rewind to before 'e'/'E'
            i = exp_pos;
        }
    }
    if i == num_start {
        return None;
    }
    let num_slice = &s[..i];
    let rest = s[i..].trim();
    if !rest.is_empty() {
        let rest_lower = rest.to_ascii_lowercase();
        let valid_unit = rest_lower == "db"
            || rest_lower == "lufs"
            || rest_lower == "lu"
            || rest_lower.starts_with("db ")
            || rest_lower.starts_with("db\t");
        if !valid_unit {
            return None;
        }
    }
    let parsed: f64 = num_slice.parse().ok()?;
    if parsed.is_finite() {
        Some(parsed)
    } else {
        None
    }
}

/// Converts a gain in decibels to a saturating Q7.8 `i16` (`floor(256 * gain_db + 0.5)` clamped to `i16`).
///
/// Non-finite inputs return `0`.
#[cfg(not(verus_keep_ghost))]
pub fn db_to_q78_clamped(gain_db: f64) -> i16 {
    if !gain_db.is_finite() {
        return 0;
    }
    let scaled = 256.0 * gain_db + 0.5;
    if scaled <= -32768.0 {
        i16::MIN
    } else if scaled >= 32767.0 {
        i16::MAX
    } else {
        clamp_q78_i64(scaled.floor() as i64)
    }
}

/// Returns `true` if `key` is a ReplayGain Vorbis comment key that should be stripped
/// after conversion to Opus EBU R128 gains.
#[cfg(not(verus_keep_ghost))]
pub fn is_replaygain_tag_key(key: &str) -> bool {
    key.eq_ignore_ascii_case("REPLAYGAIN_TRACK_GAIN")
        || key.eq_ignore_ascii_case("REPLAYGAIN_ALBUM_GAIN")
        || key.eq_ignore_ascii_case("REPLAYGAIN_TRACK_PEAK")
        || key.eq_ignore_ascii_case("REPLAYGAIN_ALBUM_PEAK")
        || key.eq_ignore_ascii_case("REPLAYGAIN_REFERENCE_LOUDNESS")
}

/// Converts ReplayGain Vorbis comments into Opus EBU R128 header gain and `R128_TRACK_GAIN`.
///
/// Rules:
/// - Default reference loudness is `-18.0 LUFS` (`89.0 dB SPL`); target is `-23.0 LUFS` (`-5.0 dB` shift).
/// - Malformed or non-finite ReplayGain tag values are ignored safely.
/// - If a valid `REPLAYGAIN_ALBUM_GAIN` is present:
///   `header_gain = db_to_q78_clamped(album_db + (-23.0 - ref_lufs))`, and if a valid
///   `REPLAYGAIN_TRACK_GAIN` is present, `r128_track_gain = Some(db_to_q78_clamped(track_db - album_db))`.
/// - If only a valid `REPLAYGAIN_TRACK_GAIN` is present (album absent or malformed):
///   `header_gain = db_to_q78_clamped(track_db + (-23.0 - ref_lufs))` and `r128_track_gain = None`.
#[cfg(not(verus_keep_ghost))]
pub fn convert_replaygain_tags<K: AsRef<str>, V: AsRef<str>>(
    tags: &[(K, V)],
) -> ReplayGainConversion {
    let mut ref_lufs: f64 = -18.0;
    let mut album_gain: Option<f64> = None;
    let mut track_gain: Option<f64> = None;

    for (k, v) in tags {
        let key = k.as_ref();
        let val = v.as_ref();
        if key.eq_ignore_ascii_case("REPLAYGAIN_REFERENCE_LOUDNESS") {
            if let Some(r) = parse_replaygain_db(val) {
                ref_lufs = if r < 0.0 { r } else { r - 89.0 - 18.0 };
            }
        } else if key.eq_ignore_ascii_case("REPLAYGAIN_ALBUM_GAIN") {
            if let Some(g) = parse_replaygain_db(val) {
                album_gain = Some(g);
            }
        } else if key.eq_ignore_ascii_case("REPLAYGAIN_TRACK_GAIN") {
            if let Some(g) = parse_replaygain_db(val) {
                track_gain = Some(g);
            }
        }
    }

    let shift_db = -23.0 - ref_lufs;
    match (album_gain, track_gain) {
        (Some(album_db), Some(track_db)) => ReplayGainConversion {
            header_gain: db_to_q78_clamped(album_db + shift_db),
            r128_track_gain: Some(db_to_q78_clamped(track_db - album_db)),
            r128_album_gain: None,
        },
        (Some(album_db), None) => ReplayGainConversion {
            header_gain: db_to_q78_clamped(album_db + shift_db),
            r128_track_gain: None,
            r128_album_gain: None,
        },
        (None, Some(track_db)) => ReplayGainConversion {
            header_gain: db_to_q78_clamped(track_db + shift_db),
            r128_track_gain: None,
            r128_album_gain: None,
        },
        (None, None) => ReplayGainConversion::default(),
    }
}
