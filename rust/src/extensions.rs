use core::convert::TryFrom;

use crate::packet::MAX_FRAMES_PER_PACKET;

/// Errors surfaced by the extension helpers, mirroring the C API codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionError {
    BadArgument,
    BufferTooSmall,
    InvalidPacket,
}

impl ExtensionError {
    #[inline]
    pub const fn code(self) -> i32 {
        match self {
            ExtensionError::BadArgument => -1,
            ExtensionError::BufferTooSmall => -2,
            ExtensionError::InvalidPacket => -4,
        }
    }
}

/// Extension descriptor used by the Opus padding helpers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpusExtensionData<'a> {
    pub id: u8,
    pub frame: i32,
    pub data: &'a [u8],
    pub len: i32,
}

#[derive(Clone)]
pub struct OpusExtensionIterator<'a> {
    data: &'a [u8],
    state: crate::verified::extensions::VerifiedExtensionIterState,
}

impl<'a> OpusExtensionIterator<'a> {
    pub fn new(data: &'a [u8], nb_frames: usize) -> Self {
        assert!(nb_frames <= MAX_FRAMES_PER_PACKET);
        let _ = i32::try_from(data.len()).expect("extension padding length fits in i32");
        Self {
            data,
            state: crate::verified::extensions::iter_state_new(data.len(), nb_frames),
        }
    }

    pub fn reset(&mut self) {
        let _ = i32::try_from(self.data.len()).expect("extension padding length fits in i32");
        crate::verified::extensions::iter_state_reset(&mut self.state, self.data.len());
    }

    pub fn set_frame_max(&mut self, frame_max: usize) {
        crate::verified::extensions::iter_state_set_frame_max(
            &mut self.state,
            frame_max,
            self.data.len(),
        );
    }

    pub fn next_extension(&mut self) -> Result<Option<OpusExtensionData<'a>>, ExtensionError> {
        let maybe_span =
            crate::verified::extensions::iter_next_extension_verified(self.data, &mut self.state)
                .map_err(|()| ExtensionError::InvalidPacket)?;
        match maybe_span {
            None => Ok(None),
            Some(span) => {
                let payload_len = span.end - span.start;
                let len = i32::try_from(payload_len).map_err(|_| ExtensionError::InvalidPacket)?;
                let frame = i32::try_from(span.frame).map_err(|_| ExtensionError::InvalidPacket)?;
                Ok(Some(OpusExtensionData {
                    id: span.id,
                    frame,
                    data: &self.data[span.start..span.end],
                    len,
                }))
            }
        }
    }

    /// Returns the first matching extension for one frame, preserving later frames.
    #[cfg(feature = "enable_qext")]
    pub(crate) fn find_for_frame(
        &mut self,
        id: u8,
        frame: usize,
    ) -> Result<Option<OpusExtensionData<'a>>, ExtensionError> {
        loop {
            let previous = self.clone();
            let Some(extension) = self.find(id)? else {
                return Ok(None);
            };
            if extension.frame < frame as i32 {
                continue;
            }
            if extension.frame == frame as i32 {
                return Ok(Some(extension));
            }
            *self = previous;
            return Ok(None);
        }
    }

    pub fn find(&mut self, id: u8) -> Result<Option<OpusExtensionData<'a>>, ExtensionError> {
        loop {
            let Some(ext) = self.next_extension()? else {
                return Ok(None);
            };
            if ext.id == id {
                return Ok(Some(ext));
            }
        }
    }
}

pub fn opus_packet_extensions_count(
    data: &[u8],
    len: usize,
    nb_frames: usize,
) -> Result<usize, ExtensionError> {
    if len > data.len() || nb_frames > MAX_FRAMES_PER_PACKET || len > i32::MAX as usize {
        return Err(ExtensionError::BadArgument);
    }
    Ok(crate::verified::extensions::count_extensions_verified(
        &data[..len],
        nb_frames,
    ))
}

pub fn opus_packet_extensions_count_ext(
    data: &[u8],
    len: usize,
    nb_frame_exts: &mut [i32],
    nb_frames: usize,
) -> Result<usize, ExtensionError> {
    if len > data.len()
        || nb_frames > MAX_FRAMES_PER_PACKET
        || len > i32::MAX as usize
        || nb_frame_exts.len() < nb_frames
    {
        return Err(ExtensionError::BadArgument);
    }
    Ok(
        crate::verified::extensions::count_extensions_per_frame_verified(
            &data[..len],
            nb_frames,
            &mut nb_frame_exts[..nb_frames],
        ),
    )
}

pub fn opus_packet_extensions_parse<'a>(
    data: &'a [u8],
    len: usize,
    nb_frames: usize,
    extensions: &mut [OpusExtensionData<'a>],
) -> Result<usize, ExtensionError> {
    if len > data.len() || nb_frames > MAX_FRAMES_PER_PACKET || len > i32::MAX as usize {
        return Err(ExtensionError::BadArgument);
    }
    let bounded = &data[..len];
    let mut iter = OpusExtensionIterator::new(bounded, nb_frames);
    let mut count = 0usize;
    while let Some(ext) = iter.next_extension()? {
        if count == extensions.len() {
            return Err(ExtensionError::BufferTooSmall);
        }
        extensions[count] = ext;
        count += 1;
    }
    Ok(count)
}

pub fn opus_packet_extensions_parse_ext<'a>(
    data: &'a [u8],
    len: usize,
    nb_frames: usize,
    extensions: &mut [OpusExtensionData<'a>],
    nb_frame_exts: &[i32],
) -> Result<usize, ExtensionError> {
    if len > data.len()
        || nb_frames > MAX_FRAMES_PER_PACKET
        || len > i32::MAX as usize
        || nb_frame_exts.len() < nb_frames
    {
        return Err(ExtensionError::BadArgument);
    }
    let bounded = &data[..len];
    let mut nb_frames_cum =
        crate::verified::extensions::build_frame_ext_offsets(nb_frame_exts, nb_frames).map_err(
            |code| {
                if code == 1 {
                    ExtensionError::BadArgument
                } else {
                    ExtensionError::InvalidPacket
                }
            },
        )?;
    let frame_ends = nb_frames_cum;

    let mut iter = OpusExtensionIterator::new(bounded, nb_frames);
    let mut count = 0usize;
    while let Some(ext) = iter.next_extension()? {
        let frame = ext.frame as usize;
        let idx = nb_frames_cum[frame];
        if idx >= extensions.len() {
            return Err(ExtensionError::BufferTooSmall);
        }
        if idx >= frame_ends[frame + 1] {
            return Err(ExtensionError::BadArgument);
        }
        extensions[idx] = ext;
        nb_frames_cum[frame] = idx + 1;
        count += 1;
    }
    Ok(count)
}

fn write_extension_payload(
    mut data: Option<&mut [u8]>,
    len: usize,
    pos: usize,
    ext: &OpusExtensionData<'_>,
    last: bool,
) -> Result<usize, ExtensionError> {
    if ext.id < 32 {
        debug_assert!(ext.len >= 0 && ext.len <= 1);
        let need = ext.len as usize;
        if len.saturating_sub(pos) < need {
            return Err(ExtensionError::BufferTooSmall);
        }
        if let Some(buf) = data.as_mut().filter(|_| need > 0) {
            buf[pos] = ext
                .data
                .first()
                .copied()
                .ok_or(ExtensionError::BadArgument)?;
        }
        Ok(pos + need)
    } else {
        let ext_len = usize::try_from(ext.len).map_err(|_| ExtensionError::BadArgument)?;
        let (length_bytes, total_bytes) =
            crate::verified::extensions::extension_payload_encoded_len(ext.id, ext_len, last)
                .ok_or(ExtensionError::BufferTooSmall)?;
        let available = len.checked_sub(pos).ok_or(ExtensionError::BufferTooSmall)?;
        if available < total_bytes {
            return Err(ExtensionError::BufferTooSmall);
        }
        if let Some(buf) = data.as_mut().filter(|_| !last) {
            let written_end =
                crate::verified::extensions::write_extension_length_lacing(buf, pos, ext_len);
            debug_assert_eq!(written_end, pos + length_bytes);
        }
        if let Some(buf) = data.as_mut() {
            buf[pos + length_bytes..pos + total_bytes]
                .copy_from_slice(ext.data.get(..ext_len).ok_or(ExtensionError::BadArgument)?);
        }
        Ok(pos + total_bytes)
    }
}

#[allow(clippy::needless_option_as_deref)]
fn write_extension(
    mut data: Option<&mut [u8]>,
    len: usize,
    pos: usize,
    ext: &OpusExtensionData<'_>,
    last: bool,
) -> Result<usize, ExtensionError> {
    if len.saturating_sub(pos) < 1 {
        return Err(ExtensionError::BufferTooSmall);
    }
    let mut pos = pos;
    let l_flag = if ext.id < 32 {
        ext.len as u8
    } else {
        u8::from(!last)
    };
    if let Some(buf) = data.as_mut() {
        buf[pos] = (ext.id << 1) + l_flag;
    }
    pos += 1;
    write_extension_payload(data, len, pos, ext, last)
}

#[allow(clippy::needless_option_as_deref)]
pub fn opus_packet_extensions_generate(
    mut data: Option<&mut [u8]>,
    len: usize,
    extensions: &[OpusExtensionData<'_>],
    nb_frames: usize,
    pad: bool,
) -> Result<usize, ExtensionError> {
    if nb_frames > MAX_FRAMES_PER_PACKET {
        return Err(ExtensionError::BadArgument);
    }
    if data.as_ref().is_some_and(|buf| len > buf.len()) {
        return Err(ExtensionError::BadArgument);
    }

    let nb_extensions = extensions.len();
    let mut frame_min_idx = [nb_extensions; MAX_FRAMES_PER_PACKET];
    let mut frame_max_idx = [0usize; MAX_FRAMES_PER_PACKET];

    for frame in 0..nb_frames {
        frame_min_idx[frame] = nb_extensions;
        frame_max_idx[frame] = 0;
    }

    for (i, ext) in extensions.iter().enumerate() {
        if !crate::verified::extensions::validate_extension_descriptor(
            ext.id,
            ext.frame,
            ext.len,
            ext.data.len(),
            nb_frames,
        ) {
            return Err(ExtensionError::BadArgument);
        }

        let frame = ext.frame as usize;
        frame_min_idx[frame] = frame_min_idx[frame].min(i);
        frame_max_idx[frame] = frame_max_idx[frame].max(i + 1);
    }

    let mut frame_repeat_idx = frame_min_idx;
    let mut curr_frame = 0usize;
    let mut pos = 0usize;
    let mut written = 0usize;

    for f in 0..nb_frames {
        let mut last_long_idx: Option<usize> = None;
        let mut _trailing_short_len = 0usize;
        let mut repeat_count = 0usize;

        if f + 1 < nb_frames {
            for i in frame_min_idx[f]..frame_max_idx[f] {
                if extensions[i].frame as usize == f {
                    let mut g = f + 1;
                    while g < nb_frames {
                        if frame_repeat_idx[g] >= frame_max_idx[g] {
                            break;
                        }
                        debug_assert_eq!(extensions[frame_repeat_idx[g]].frame as usize, g);
                        if extensions[frame_repeat_idx[g]].id != extensions[i].id {
                            break;
                        }
                        if extensions[frame_repeat_idx[g]].id < 32
                            && extensions[frame_repeat_idx[g]].len != extensions[i].len
                        {
                            break;
                        }
                        g += 1;
                    }
                    if g < nb_frames {
                        break;
                    }
                    if extensions[i].id >= 32 {
                        last_long_idx = Some(frame_repeat_idx[nb_frames - 1]);
                        _trailing_short_len = 0;
                    } else {
                        _trailing_short_len += extensions[i].len as usize;
                    }
                    for g in f + 1..nb_frames {
                        let mut j = frame_repeat_idx[g].saturating_add(1);
                        while j < frame_max_idx[g] && extensions[j].frame as usize != g {
                            j += 1;
                        }
                        frame_repeat_idx[g] = j;
                    }
                    repeat_count += 1;
                    frame_repeat_idx[f] = i;
                }
            }
        }

        for i in frame_min_idx[f]..frame_max_idx[f] {
            if extensions[i].frame as usize == f {
                if f != curr_frame {
                    let diff = f - curr_frame;
                    if len.saturating_sub(pos) < 2 {
                        return Err(ExtensionError::BufferTooSmall);
                    }
                    if diff == 1 {
                        if let Some(buf) = data.as_deref_mut() {
                            buf[pos] = 0x02;
                        }
                        pos += 1;
                    } else {
                        if let Some(buf) = data.as_deref_mut() {
                            buf[pos] = 0x03;
                        }
                        pos += 1;
                        if len.saturating_sub(pos) < 1 {
                            return Err(ExtensionError::BufferTooSmall);
                        }
                        if let Some(buf) = data.as_deref_mut() {
                            buf[pos] = diff as u8;
                        }
                        pos += 1;
                    }
                    curr_frame = f;
                }

                pos = write_extension(
                    data.as_deref_mut(),
                    len,
                    pos,
                    &extensions[i],
                    written + 1 == nb_extensions,
                )?;
                written += 1;

                if repeat_count > 0 && frame_repeat_idx[f] == i {
                    let nb_repeated = repeat_count * (nb_frames - (f + 1));
                    let last = written + nb_repeated == nb_extensions
                        || (last_long_idx.is_none() && i + 1 >= frame_max_idx[f]);
                    if len.saturating_sub(pos) < 1 {
                        return Err(ExtensionError::BufferTooSmall);
                    }
                    if let Some(buf) = data.as_deref_mut() {
                        buf[pos] = 0x04 + u8::from(!last);
                    }
                    pos += 1;
                    for g in f + 1..nb_frames {
                        let mut j = frame_min_idx[g];
                        while j < frame_repeat_idx[g] {
                            if extensions[j].frame as usize == g {
                                pos = write_extension_payload(
                                    data.as_deref_mut(),
                                    len,
                                    pos,
                                    &extensions[j],
                                    last && Some(j) == last_long_idx,
                                )?;
                                written += 1;
                            }
                            j += 1;
                        }
                        frame_min_idx[g] = frame_repeat_idx[g];
                    }
                    if last {
                        curr_frame += 1;
                    }
                }
            }
        }
    }

    debug_assert_eq!(written, nb_extensions);

    if pad && pos < len {
        let padding = len - pos;
        if let Some(buf) = data.as_deref_mut() {
            buf.copy_within(0..pos, padding);
            for byte in buf.iter_mut().take(padding) {
                *byte = 0x01;
            }
        }
        pos += padding;
    }

    Ok(pos)
}

#[cfg(all(test, feature = "enable_qext"))]
mod qext_tests {
    use super::*;

    #[test]
    fn qext_frame_lookup_preserves_future_frames_and_skips_duplicates() {
        let extensions = [
            OpusExtensionData {
                id: 3,
                frame: 0,
                data: &[7],
                len: 1,
            },
            OpusExtensionData {
                id: 124,
                frame: 1,
                data: &[10],
                len: 1,
            },
            OpusExtensionData {
                id: 124,
                frame: 1,
                data: &[11],
                len: 1,
            },
            OpusExtensionData {
                id: 124,
                frame: 3,
                data: &[12],
                len: 1,
            },
        ];
        let mut padding = [0; 64];
        let len =
            opus_packet_extensions_generate(Some(&mut padding), 64, &extensions, 5, false).unwrap();
        let mut iterator = OpusExtensionIterator::new(&padding[..len], 5);
        for (frame, expected) in [None, Some(10), None, Some(12), None]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                iterator
                    .find_for_frame(124, frame)
                    .unwrap()
                    .map(|extension| extension.data[0]),
                expected
            );
        }
    }
}
