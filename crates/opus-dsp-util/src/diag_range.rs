//! Exact `xiph/opus-tools/src/diag_range.c` `--save-range` diagnostic formatter
//! for single-stream and multistream Opus packets.

use std::io::Write;

use crate::DspUtilError;

/// Writer emitting `diag_range.c`-compatible `--save-range` diagnostic lines.
#[derive(Debug)]
pub struct RangeDiagWriter<W> {
    writer: W,
}

impl<W: Write> RangeDiagWriter<W> {
    /// Creates a new `RangeDiagWriter` wrapping `writer`.
    pub fn new(writer: W) -> Result<Self, DspUtilError> {
        Ok(Self { writer })
    }

    /// Consumes the writer and returns the inner `W` after flushing.
    pub fn into_inner(mut self) -> Result<W, DspUtilError> {
        self.writer.flush()?;
        Ok(self.writer)
    }

    /// Flushes the underlying writer.
    pub fn flush(&mut self) -> Result<(), DspUtilError> {
        self.writer.flush()?;
        Ok(())
    }

    /// Emits a single-stream single-frame diagnostic line matching `diag_range.c` grammar.
    pub fn write_frame(
        &mut self,
        frame_bytes: usize,
        final_range: u32,
        toc: u8,
    ) -> Result<(), DspUtilError> {
        let (mode, bw, ch, spf) = decode_toc_fields(toc);
        let payload_len = frame_bytes.saturating_sub(1);
        writeln!(
            self.writer,
            "{spf}, {frame_bytes}, [[1, {payload_len}], {mode}, {bw}, {ch}, {spf}, {final_range}]"
        )?;
        Ok(())
    }

    /// Emits a full single-stream or multistream Opus packet diagnostic line matching
    /// `xiph/opus-tools/src/diag_range.c:save_range` byte-for-byte.
    ///
    /// - `frame_size`: total samples per channel at 48 kHz covered by this packet
    /// - `packet`: raw Opus multistream packet bytes
    /// - `rngs`: one final range coder state (`OPUS_GET_FINAL_RANGE`) per elementary Opus stream
    pub fn save_range(
        &mut self,
        frame_size: usize,
        packet: &[u8],
        rngs: &[u32],
    ) -> Result<(), DspUtilError> {
        use std::fmt::Write as _;

        if rngs.is_empty() || packet.is_empty() {
            return Err(DspUtilError::MalformedHeader);
        }

        let mut line = String::new();
        let _ = write!(line, "{frame_size}, {}, ", packet.len());

        let mut remaining = packet;
        let nb_streams = rngs.len();

        for (i, &rng) in rngs.iter().enumerate() {
            let self_delimited = i + 1 != nb_streams;
            let parsed = parse_opus_subpacket(remaining, self_delimited)?;

            let _ = write!(line, "[[{}", parsed.payload_offset);
            for &sz in &parsed.frame_sizes[..parsed.frame_count] {
                let _ = write!(line, ", {sz}");
            }

            let (mode, bw, ch, spf) = decode_toc_fields(parsed.toc);
            let sep = if i + 1 == nb_streams { "\n" } else { ", " };
            let _ = write!(line, "], {mode}, {bw}, {ch}, {spf}, {rng}]{sep}");

            if parsed.packet_offset > remaining.len() {
                return Err(DspUtilError::MalformedHeader);
            }
            remaining = &remaining[parsed.packet_offset..];
        }

        self.writer.write_all(line.as_bytes())?;
        Ok(())
    }
}

/// Decodes TOC byte into `(mode, bandwidth, channels_char, samples_per_frame_48k)`.
pub(crate) fn decode_toc_fields(toc: u8) -> (&'static str, &'static str, char, usize) {
    let cfg = toc >> 3;
    let mode = match cfg {
        0..=11 => "LP",
        12..=15 => "HYB",
        _ => "MDCT",
    };
    let bw = match cfg {
        0..=3 | 16..=19 => "NB",
        4..=7 => "MB",
        8..=11 | 20..=23 => "WB",
        12..=13 | 24..=27 => "SWB",
        _ => "FB",
    };
    let ch = if (toc & 0x04) != 0 { 'S' } else { 'M' };
    let spf = match cfg {
        0..=11 => [480usize, 960, 1920, 2880][(cfg % 4) as usize],
        12..=15 => [480usize, 960][((cfg - 12) % 2) as usize],
        _ => [120usize, 240, 480, 960][((cfg - 16) % 4) as usize],
    };
    (mode, bw, ch, spf)
}

struct ParsedSubpacket {
    toc: u8,
    frame_count: usize,
    frame_sizes: [usize; 48],
    payload_offset: usize,
    packet_offset: usize,
}

fn parse_frame_len(data: &[u8]) -> Result<(usize, usize), DspUtilError> {
    if data.is_empty() {
        return Err(DspUtilError::MalformedHeader);
    }
    let b0 = data[0] as usize;
    if b0 < 252 {
        Ok((b0, 1))
    } else {
        if data.len() < 2 {
            return Err(DspUtilError::MalformedHeader);
        }
        let b1 = data[1] as usize;
        Ok((4 * b1 + b0, 2))
    }
}

/// Exact port of RFC 6716 §3.2 / Appendix B / `diag_range.c:opus_packet_parse_impl`.
fn parse_opus_subpacket(
    data: &[u8],
    self_delimited: bool,
) -> Result<ParsedSubpacket, DspUtilError> {
    if data.is_empty() {
        return Err(DspUtilError::MalformedHeader);
    }

    let toc = data[0];
    let code = toc & 0x03;
    let mut pos = 1usize;
    let mut len = data.len() - 1;
    let mut pad = 0usize;
    let mut frame_sizes = [0usize; 48];

    let (count, cbr, mut last_size_explicit) = match code {
        0 => (1usize, true, false),
        1 => (2usize, true, false),
        2 => {
            let (s0, consumed) = parse_frame_len(&data[pos..])?;
            if consumed > len {
                return Err(DspUtilError::MalformedHeader);
            }
            pos += consumed;
            len -= consumed;
            if s0 > len {
                return Err(DspUtilError::MalformedHeader);
            }
            frame_sizes[0] = s0;
            (2usize, false, false)
        }
        _ => {
            // Code 3: arbitrary number of frames
            if len < 1 {
                return Err(DspUtilError::MalformedHeader);
            }
            let ch = data[pos];
            pos += 1;
            len -= 1;
            let count = (ch & 0x3F) as usize;
            if count == 0 || count > 48 {
                return Err(DspUtilError::MalformedHeader);
            }
            let vbr = (ch & 0x80) != 0;
            let has_pad = (ch & 0x40) != 0;

            // Validate total duration <= 120 ms (5760 samples at 48 kHz)
            let (_, _, _, spf) = decode_toc_fields(toc);
            if count * spf > 5760 {
                return Err(DspUtilError::MalformedHeader);
            }

            if has_pad {
                loop {
                    if len < 1 {
                        return Err(DspUtilError::MalformedHeader);
                    }
                    let p = data[pos] as usize;
                    pos += 1;
                    len -= 1;
                    let pad_incr = if p == 255 { 254 } else { p };
                    if pad_incr > len {
                        return Err(DspUtilError::MalformedHeader);
                    }
                    len -= pad_incr;
                    pad += pad_incr;
                    if p != 255 {
                        break;
                    }
                }
            }

            if vbr {
                for slot in frame_sizes.iter_mut().take(count - 1) {
                    let (sz, consumed) = parse_frame_len(&data[pos..])?;
                    if consumed > len {
                        return Err(DspUtilError::MalformedHeader);
                    }
                    pos += consumed;
                    len -= consumed;
                    if sz > len {
                        return Err(DspUtilError::MalformedHeader);
                    }
                    *slot = sz;
                }
                (count, false, false)
            } else {
                (count, true, false)
            }
        }
    };

    if self_delimited {
        let (last_sz, consumed) = parse_frame_len(&data[pos..])?;
        if consumed > len {
            return Err(DspUtilError::MalformedHeader);
        }
        pos += consumed;
        len -= consumed;
        if last_sz > 1275 {
            return Err(DspUtilError::MalformedHeader);
        }
        frame_sizes[count - 1] = last_sz;
        last_size_explicit = true;
    }

    let payload_offset = pos;

    if cbr {
        let per_frame = if last_size_explicit {
            frame_sizes[count - 1]
        } else {
            if !len.is_multiple_of(count) {
                return Err(DspUtilError::MalformedHeader);
            }
            len / count
        };
        if per_frame > 1275 || per_frame.saturating_mul(count) > len {
            return Err(DspUtilError::MalformedHeader);
        }
        for slot in frame_sizes.iter_mut().take(count) {
            *slot = per_frame;
        }
    } else {
        let prefix_sum: usize = frame_sizes[..count - 1].iter().sum();
        if last_size_explicit {
            let total_frames = prefix_sum.saturating_add(frame_sizes[count - 1]);
            if total_frames > len {
                return Err(DspUtilError::MalformedHeader);
            }
        } else {
            if prefix_sum > len {
                return Err(DspUtilError::MalformedHeader);
            }
            let last = len - prefix_sum;
            if last > 1275 {
                return Err(DspUtilError::MalformedHeader);
            }
            frame_sizes[count - 1] = last;
        }
    }

    let total_payload: usize = frame_sizes[..count].iter().sum();
    let packet_offset = payload_offset
        .checked_add(total_payload)
        .and_then(|v| v.checked_add(pad))
        .ok_or(DspUtilError::MalformedHeader)?;

    if packet_offset > data.len() {
        return Err(DspUtilError::MalformedHeader);
    }

    Ok(ParsedSubpacket {
        toc,
        frame_count: count,
        frame_sizes,
        payload_offset,
        packet_offset,
    })
}
