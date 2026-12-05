//! `opusenc --picture` specification parser and icon validator matching
//! `xiph/opus-tools@41105874/src/opusenc.c` & `picture.c`.

use std::fs::File;
use std::io::Read;

use ogg_opus::{parse_image_info, ImageFormat, OpusPictureTag};

/// Maximum single picture file size accepted (64 MiB) to guard against DoS.
const MAX_PICTURE_BYTES: usize = 64 * 1024 * 1024;

/// Tracks single-occurrence icon types (`1` = 32x32 PNG file icon, `2` = other file icon)
/// across all pictures embedded into an Ogg Opus output stream.
#[derive(Debug, Default, Clone, Copy)]
pub struct PictureIconTracker {
    seen_mask: u8,
}

impl PictureIconTracker {
    /// Registers `picture_type` and rejects duplicate type `1` or type `2` icons.
    pub fn check_and_record(&mut self, picture_type: u32) -> Result<(), String> {
        if picture_type == 1 || picture_type == 2 {
            let bit = 1u8 << picture_type;
            if (self.seen_mask & bit) != 0 {
                let label = if picture_type == 1 {
                    "32x32 PNG file icon"
                } else {
                    "other file icon"
                };
                return Err(format!(
                    "Error: only one picture of type {picture_type} ({label}) is allowed"
                ));
            }
            self.seen_mask |= bit;
        }
        Ok(())
    }
}

/// Parses an `opusenc --picture <spec>` argument into a validated [`OpusPictureTag`].
///
/// Follows the exact C `opusenc.c` file-first rule:
/// 1. First attempts to open `spec` as a regular file on disk (even if its filename contains `'|'`).
///    If it exists and is readable, uses `picture_type = 3` (Front cover) and empty description.
/// 2. Otherwise, if `spec` contains `'|'`, parses the 5 pipe-delimited fields:
///    `[TYPE]|[MEDIA-TYPE]|[DESCRIPTION]|[WIDTHxHEIGHTxDEPTH[/COLORS]]|FILENAME`
///    rejecting fewer than 4 pipes, `TYPE > 20`, or `MEDIA-TYPE == "-->"`.
/// 3. Detects image format, dimensions, depth, and palette color count from file magic/headers,
///    enforces that type `1` is a `32x32` PNG, and enforces uniqueness of types `1` and `2`.
pub fn parse_picture_spec(
    spec: &str,
    tracker: &mut PictureIconTracker,
) -> Result<OpusPictureTag, String> {
    let (picture_type, description, mut file, path_label) = match open_regular_file(spec) {
        Some(f) => (3u32, String::new(), f, spec.to_string()),
        None => {
            if !spec.contains('|') {
                return Err(format!("Error opening picture file '{spec}'"));
            }
            let parts: Vec<&str> = spec.splitn(5, '|').collect();
            if parts.len() != 5 {
                return Err(format!(
                    "Not enough fields in picture specification:\n  {spec}\n\
                     The format is [TYPE]|[MEDIA-TYPE]|[DESCRIPTION]|[WIDTHxHEIGHTxDEPTH[/COLORS]]|FILENAME"
                ));
            }

            let type_str = parts[0];
            let media_type = parts[1];
            let desc = parts[2];
            // parts[3] = optional dimensions (ignored on input; auto-detected from file bytes)
            let filename = parts[4];

            let picture_type = if type_str.is_empty() {
                3u32
            } else {
                let parsed: u32 = type_str.parse().map_err(|_| {
                    format!(
                        "Invalid picture type: {type_str}\n\
                         Picture type must be in the range 0 to 20; see --help-picture."
                    )
                })?;
                if parsed > 20 {
                    return Err(format!(
                        "Invalid picture type: {type_str}\n\
                         Picture type must be in the range 0 to 20; see --help-picture."
                    ));
                }
                parsed
            };

            if media_type == "-->" {
                return Err(
                    "Picture URLs are no longer supported.\nSee --help-picture.".to_string()
                );
            }

            if filename.is_empty() {
                return Err(format!(
                    "Not enough fields in picture specification:\n  {spec}"
                ));
            }

            let f = open_regular_file(filename)
                .ok_or_else(|| format!("Error opening picture file '{filename}'"))?;
            (picture_type, desc.to_string(), f, filename.to_string())
        }
    };

    let mut data = Vec::new();
    let mut limited = (&mut file).take((MAX_PICTURE_BYTES as u64) + 1);
    limited
        .read_to_end(&mut data)
        .map_err(|e| format!("Error reading picture file '{path_label}': {e}"))?;
    if data.is_empty() {
        return Err(format!("Picture file '{path_label}' is empty"));
    }
    if data.len() > MAX_PICTURE_BYTES {
        return Err(format!(
            "Picture file '{path_label}' exceeds maximum allowed size"
        ));
    }

    let info = parse_image_info(&data).ok_or_else(|| {
        format!(
            "Error parsing picture file '{path_label}': unsupported or invalid image (must be PNG, JPEG, or GIF)"
        )
    })?;

    if picture_type == 1 && (info.format != ImageFormat::Png || info.width != 32 || info.height != 32)
    {
        return Err(format!(
            "Error: picture type 1 must be a 32x32 PNG (got {} {}x{})",
            info.mime(),
            info.width,
            info.height
        ));
    }

    tracker.check_and_record(picture_type)?;

    Ok(OpusPictureTag {
        picture_type,
        mime_type: info.mime().to_string(),
        description,
        width: info.width,
        height: info.height,
        depth: info.depth,
        colors: info.colors,
        data,
    })
}

fn open_regular_file(path: &str) -> Option<File> {
    let f = File::open(path).ok()?;
    let meta = f.metadata().ok()?;
    if meta.is_file() {
        Some(f)
    } else {
        None
    }
}
