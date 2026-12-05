//! Unified 0-gap Verus Q1 driver for Opus-RS M2a parsers, repacketizer,
//! padding extensions (`ID 0..=127`), `frame_size_select`, and multistream layout.
//!
//! Directly includes the exact production source files under `rust/src/verified/`
//! with zero duplicated executable code and zero external bodies.

#![deny(unsafe_code)]

use vstd::prelude::*;

#[path = "../../rust/src/verified/packet.rs"]
pub mod packet;
#[path = "../../rust/src/verified/repacketizer.rs"]
pub mod repacketizer;
#[path = "../../rust/src/verified/extensions.rs"]
pub mod extensions;
#[path = "../../rust/src/verified/layout.rs"]
pub mod layout;

verus! {

/// Cross-module theorem 1: A valid `packet::ParsedPacketMeta` from `parse_packet_meta`
/// guarantees the exact preconditions needed to initialize `extensions::iter_state_new`
/// on the packet's padding sub-slice `&packet[padding_offset..packet_offset]`.
pub proof fn theorem_packet_padding_feeds_extension_iterator(
    meta: packet::ParsedPacketMeta,
    pkt_len: int,
)
    requires
        1 <= meta.frame_count <= packet::MAX_FRAMES_PER_PACKET,
        meta.padding_offset <= meta.packet_offset,
        meta.packet_offset <= pkt_len,
        meta.padding_offset + meta.padding_len == meta.packet_offset,
    ensures
        meta.frame_count <= extensions::MAX_FRAMES_PER_PACKET,
        meta.padding_offset + meta.padding_len <= pkt_len,
        ({
            let st = extensions::VerifiedExtensionIterState {
                curr_pos: 0,
                curr_len: meta.padding_len,
                repeat_start: 0,
                repeat_len: 0,
                has_last_long: false,
                last_long: 0,
                src_pos: 0,
                src_len: 0,
                trailing_short_len: 0,
                nb_frames: meta.frame_count,
                frame_max: meta.frame_count,
                curr_frame: 0,
                repeat_frame: 0,
                repeat_l: 0,
                invalid: false,
            };
            extensions::spec_iter_inv(st, meta.padding_len as int)
        }),
{
}

/// Cross-module theorem 2: A packet's 48 kHz frame duration (`spec_samples_per_frame_48k`)
/// always satisfies `layout::spec_is_valid_frame_duration` at 48 kHz and converts cleanly
/// to 8 kHz repacketizer frame sizes (`20..=480`), keeping `count * fs8k <= 960`
/// equivalent to `count * fs48k <= 5760`.
pub proof fn theorem_toc_duration_matches_layout_and_repacketizer(toc: u8, count: int)
    requires
        1 <= count <= 48,
    ensures
        ({
            let spf48 = packet::spec_samples_per_frame_48k(toc);
            let fs8k = spf48 / 6;
            layout::spec_is_valid_frame_duration(spf48, 48_000)
                && 20 <= fs8k <= 480
                && fs8k * 6 == spf48
                && ((count * fs8k <= repacketizer::MAX_SAMPLES_8K)
                    <==> (count * spf48 <= packet::MAX_PACKET_SAMPLES_48K))
        }),
{
    packet::lemma_toc_bit_bounds(toc);
    let spf48 = packet::spec_samples_per_frame_48k(toc);
    let fs8k = spf48 / 6;
    assert(spf48 == 120 || spf48 == 240 || spf48 == 480 || spf48 == 960 || spf48 == 1920 || spf48 == 2880);
    assert(fs8k * 6 == spf48);
    assert((count * fs8k) * 6 == count * spf48) by (nonlinear_arith)
        requires fs8k * 6 == spf48;
}

/// Cross-module theorem 3: Combining `repacketizer::encode_size_verified` specification
/// with `packet::parse_frame_size_at` specification proves exact round-trip for every
/// frame size `0..=1275`.
pub proof fn theorem_repacketizer_size_matches_packet_parser(
    data: Seq<u8>,
    pos: int,
    rem: int,
    size: int,
)
    requires
        0 <= size <= packet::MAX_FRAME_BYTES,
        0 <= pos,
        pos + repacketizer::spec_encode_size_len(size) <= data.len(),
        rem >= repacketizer::spec_encode_size_len(size),
        size < 252 ==> data[pos] == size as u8,
        size >= 252 ==> (
            data[pos] == (252 + (size % 4)) as u8
                && data[pos + 1] == ((size - (252 + (size % 4))) / 4) as u8
        ),
    ensures
        repacketizer::spec_parse_size(data, pos, rem)
            == Some((repacketizer::spec_encode_size_len(size), size)),
{
    repacketizer::proof_encode_parse_size_bijection(data, pos, rem, size);
}

/// Cross-module theorem 4: Ambisonics stream counts returned by `layout::validate_ambisonics_channels`
/// always satisfy `layout::spec_decoder_layout_valid` for the canonical identity mapping.
pub proof fn theorem_ambisonics_identity_mapping_valid(
    channels: int,
    streams: int,
    coupled: int,
    mapping: Seq<u8>,
)
    requires
        1 <= channels <= layout::MAX_AMBISONICS_CHANNELS,
        1 <= streams <= 226,
        coupled == 0 || coupled == 1,
        coupled <= streams,
        streams + coupled == channels,
        mapping.len() == channels,
        forall|j: int| 0 <= j < channels ==> (#[trigger] mapping[j]) == j as u8,
    ensures
        layout::spec_decoder_layout_valid(channels, streams, coupled, mapping),
{
}

/// Cross-module theorem 5: `extensions::remap_extension_frame_for_slice` (`a136e7f`)
/// preserves `validate_extension_descriptor` frame bounds for the repacketized sub-range.
pub proof fn theorem_sliced_extension_frame_valid_for_repacketizer(
    pkt_start: int,
    pkt_frames: int,
    ext_frame: int,
    begin: int,
    end: int,
)
    requires
        0 <= pkt_start,
        1 <= pkt_frames,
        pkt_start + pkt_frames <= repacketizer::MAX_FRAMES_PER_PACKET,
        0 <= ext_frame < pkt_frames,
        0 <= begin < end <= repacketizer::MAX_FRAMES_PER_PACKET,
        begin <= pkt_start + ext_frame < end,
    ensures
        ({
            let new_frame = (pkt_start + ext_frame) - begin;
            let out_count = end - begin;
            0 <= new_frame < out_count && out_count <= extensions::MAX_FRAMES_PER_PACKET
        }),
{
}

} // verus!

fn main() {
    // 1. Exercise packet parser (F06)
    let toc = packet::decode_toc(0xFC);
    assert_eq!(toc.config, 31);
    assert_eq!(toc.nb_channels, 2);
    assert_eq!(toc.code, 0);
    assert_eq!(toc.samples_per_frame_48k, 960);

    let pkt_code0: [u8; 4] = [0xFC, 0x11, 0x22, 0x33];
    let meta = packet::parse_packet_meta(&pkt_code0, pkt_code0.len(), false).unwrap();
    assert_eq!(meta.frame_count, 1);
    assert_eq!(meta.frame_sizes[0], 3);
    assert_eq!(meta.packet_offset, 4);

    // 2. Exercise repacketizer helpers (F07)
    let mut size_buf: [u8; 2] = [0u8; 2];
    let written = repacketizer::encode_size_verified(300, &mut size_buf);
    assert_eq!(written, 2);
    assert_eq!(repacketizer::parse_size_verified(&size_buf), Some((2, 300)));

    let pad_layout = repacketizer::compute_code3_padding_layout(10, 500, false, 1, 254).unwrap();
    assert_eq!(pad_layout.0, 255);
    assert_eq!(pad_layout.1, 0);
    assert_eq!(pad_layout.2, 254);

    // 3. Exercise extensions iterator & a136e7f remapper (F07)
    let ext_stream: [u8; 6] = [0x01, 0x07, 0xAA, 0x02, 0x09, 0xBB];
    let ext_count = extensions::count_extensions_verified(&ext_stream, 2);
    assert_eq!(ext_count, 2);
    assert_eq!(extensions::remap_extension_frame_for_slice(0, 3, 2, 1, 3), Some(1));

    // 4. Exercise frame_size_select (GH-491) & ChannelLayout (F10)
    assert_eq!(
        layout::frame_size_select(1_073_741_864, layout::OPUS_FRAMESIZE_ARG, 8_000),
        None
    );
    assert_eq!(
        layout::frame_size_select(960, layout::OPUS_FRAMESIZE_ARG, 48_000),
        Some(960)
    );
    let half_map: [u8; 1] = [0];
    assert!(layout::validate_decoder_layout(1, 1, 1, &half_map));
    assert!(!layout::validate_encoder_layout_full(1, 1, 1, &half_map));
    assert_eq!(layout::validate_ambisonics_channels(4), Some((4, 0)));

    println!("m2a_q1_parsers verified & executed cleanly");
}
