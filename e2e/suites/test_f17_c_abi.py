"""Opaque-box E2E tests for F17 (Thin extern "C" libopus ABI Layer — Q4).

Covers:
- F17: Thin extern "C" ABI Layer (5 Tier 1 + 5 Tier 2 = 10 tests)
Links strictly against target/release/libopus_rs.{so,a} via gcc & clang (zero fallback to C libopus).
"""

from __future__ import annotations

from e2e.lib.harness import TestContext, register_test
from e2e.lib.probes import compile_and_run_c_driver


@register_test(
    "F17_T1_01_c_abi_dynamic_and_static_link_all_symbols",
    1,
    ("F17",),
    "gcc & clang compile and link dynamic libopus_rs.so and static libopus_rs.a resolving all libopus symbols",
)
def test_f17_t1_01_c_abi_dynamic_and_static_link_all_symbols(ctx: TestContext) -> None:
    c_src = r"""
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "opus.h"
#include "opus_multistream.h"
#include "opus_projection.h"

/* Force linker resolution of EVERY required exported symbol across opus.h, opus_multistream.h, opus_projection.h */
static void * volatile sym_table[64];

int main(void) {
    int k = 0;
    /* Core info */
    sym_table[k++] = (void *)(uintptr_t)opus_strerror;
    sym_table[k++] = (void *)(uintptr_t)opus_get_version_string;
    /* Encoder */
    sym_table[k++] = (void *)(uintptr_t)opus_encoder_get_size;
    sym_table[k++] = (void *)(uintptr_t)opus_encoder_create;
    sym_table[k++] = (void *)(uintptr_t)opus_encoder_init;
    sym_table[k++] = (void *)(uintptr_t)opus_encode;
    sym_table[k++] = (void *)(uintptr_t)opus_encode24;
    sym_table[k++] = (void *)(uintptr_t)opus_encode_float;
    sym_table[k++] = (void *)(uintptr_t)opus_encoder_destroy;
    sym_table[k++] = (void *)(uintptr_t)opus_encoder_ctl;
    /* Decoder */
    sym_table[k++] = (void *)(uintptr_t)opus_decoder_get_size;
    sym_table[k++] = (void *)(uintptr_t)opus_decoder_create;
    sym_table[k++] = (void *)(uintptr_t)opus_decoder_init;
    sym_table[k++] = (void *)(uintptr_t)opus_decode;
    sym_table[k++] = (void *)(uintptr_t)opus_decode24;
    sym_table[k++] = (void *)(uintptr_t)opus_decode_float;
    sym_table[k++] = (void *)(uintptr_t)opus_decoder_destroy;
    sym_table[k++] = (void *)(uintptr_t)opus_decoder_ctl;
    /* Packet & soft-clip */
    sym_table[k++] = (void *)(uintptr_t)opus_packet_parse;
    sym_table[k++] = (void *)(uintptr_t)opus_packet_get_bandwidth;
    sym_table[k++] = (void *)(uintptr_t)opus_packet_get_samples_per_frame;
    sym_table[k++] = (void *)(uintptr_t)opus_packet_get_nb_channels;
    sym_table[k++] = (void *)(uintptr_t)opus_packet_get_nb_frames;
    sym_table[k++] = (void *)(uintptr_t)opus_packet_get_nb_samples;
    sym_table[k++] = (void *)(uintptr_t)opus_packet_has_lbrr;
    sym_table[k++] = (void *)(uintptr_t)opus_decoder_get_nb_samples;
    sym_table[k++] = (void *)(uintptr_t)opus_pcm_soft_clip;
    /* Repacketizer & padding */
    sym_table[k++] = (void *)(uintptr_t)opus_repacketizer_get_size;
    sym_table[k++] = (void *)(uintptr_t)opus_repacketizer_init;
    sym_table[k++] = (void *)(uintptr_t)opus_repacketizer_create;
    sym_table[k++] = (void *)(uintptr_t)opus_repacketizer_destroy;
    sym_table[k++] = (void *)(uintptr_t)opus_repacketizer_cat;
    sym_table[k++] = (void *)(uintptr_t)opus_repacketizer_out_range;
    sym_table[k++] = (void *)(uintptr_t)opus_repacketizer_get_nb_frames;
    sym_table[k++] = (void *)(uintptr_t)opus_repacketizer_out;
    sym_table[k++] = (void *)(uintptr_t)opus_packet_pad;
    sym_table[k++] = (void *)(uintptr_t)opus_packet_unpad;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_packet_pad;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_packet_unpad;
    /* Multistream */
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_encoder_get_size;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_surround_encoder_get_size;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_encoder_create;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_surround_encoder_create;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_encoder_init;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_surround_encoder_init;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_encode;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_encode24;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_encode_float;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_encoder_destroy;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_encoder_ctl;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_decoder_get_size;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_decoder_create;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_decoder_init;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_decode;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_decode24;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_decode_float;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_decoder_ctl;
    sym_table[k++] = (void *)(uintptr_t)opus_multistream_decoder_destroy;
    /* Projection */
    sym_table[k++] = (void *)(uintptr_t)opus_projection_ambisonics_encoder_get_size;
    sym_table[k++] = (void *)(uintptr_t)opus_projection_ambisonics_encoder_create;
    sym_table[k++] = (void *)(uintptr_t)opus_projection_ambisonics_encoder_init;
    sym_table[k++] = (void *)(uintptr_t)opus_projection_encode;
    sym_table[k++] = (void *)(uintptr_t)opus_projection_encode24;
    sym_table[k++] = (void *)(uintptr_t)opus_projection_encode_float;

    /* Additional projection symbols verified via runtime calls */
    int err = 0, st = 0, cp = 0;
    OpusProjectionEncoder *pe = opus_projection_ambisonics_encoder_create(48000, 4, 3, &st, &cp, OPUS_APPLICATION_AUDIO, &err);
    if (!pe || err != OPUS_OK) return 1;
    opus_int32 msz = 0;
    if (opus_projection_encoder_ctl(pe, OPUS_PROJECTION_GET_DEMIXING_MATRIX_SIZE(&msz)) != OPUS_OK || msz <= 0) return 2;
    unsigned char *mat = (unsigned char *)malloc((size_t)msz);
    if (opus_projection_encoder_ctl(pe, OPUS_PROJECTION_GET_DEMIXING_MATRIX(mat, msz)) != OPUS_OK) return 3;
    if (opus_projection_decoder_get_size(4, st, cp) <= 0) return 4;
    OpusProjectionDecoder *pd = opus_projection_decoder_create(48000, 4, st, cp, mat, msz, &err);
    if (!pd || err != OPUS_OK) return 5;
    opus_int32 sr = 0;
    if (opus_projection_decoder_ctl(pd, OPUS_GET_SAMPLE_RATE(&sr)) != OPUS_OK || sr != 48000) return 6;
    opus_projection_decoder_destroy(pd);
    opus_projection_encoder_destroy(pe);
    free(mat);

    const char *ver = opus_get_version_string();
    if (!ver || strlen(ver) == 0) return 7;
    if (opus_encoder_get_size(2) <= 0 || opus_decoder_get_size(2) <= 0) return 8;
    if (k < 60) return 9;
    printf("ALL_SYMBOLS_OK count=%d ver=%s\n", k, ver);
    return 0;
}
"""
    for compiler in ("gcc", "clang"):
        for mode in ("dynamic", "static"):
            res = compile_and_run_c_driver(
                ctx,
                c_src,
                link_mode=mode,
                compiler=compiler,
                driver_name=f"f17_syms_{compiler}_{mode}",
            )
            ctx.assert_rc(res, 0, f"C ABI {compiler} ({mode}) symbol resolution failed")
            ctx.assert_contains("ALL_SYMBOLS_OK", res.stdout_text)


@register_test(
    "F17_T1_02_c_abi_encode_decode_i16_i24_f32",
    1,
    ("F17",),
    "C ABI round-trips i16, i24, and f32 (including malloc+init) for 48kHz mono/stereo with >20dB SNR",
)
def test_f17_t1_02_c_abi_encode_decode_i16_i24_f32(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include "opus.h"

static int check_ch(int ch) {
    int esz = opus_encoder_get_size(ch);
    int dsz = opus_decoder_get_size(ch);
    if (esz <= 0 || dsz <= 0) return 1;

    /* Manual allocation + *_init */
    OpusEncoder *enc = (OpusEncoder *)malloc((size_t)esz);
    OpusDecoder *dec = (OpusDecoder *)malloc((size_t)dsz);
    if (!enc || !dec) return 2;
    if (opus_encoder_init(enc, 48000, ch, OPUS_APPLICATION_AUDIO) != OPUS_OK) return 3;
    if (opus_decoder_init(dec, 48000, ch) != OPUS_OK) return 4;
    opus_encoder_ctl(enc, OPUS_SET_BITRATE(128000));

    int lookahead = 0;
    opus_encoder_ctl(enc, OPUS_GET_LOOKAHEAD(&lookahead));

    const int nf = 8, fs = 960;
    opus_int16 i16_in[960 * 2], i16_out[960 * 2];
    opus_int32 i24_in[960 * 2], i24_out[960 * 2];
    float f32_ref[8 * 960 * 2], f32_dec[8 * 960 * 2];
    unsigned char pkt[4000];

    /* 1) i16 */
    for (int f = 0; f < nf; f++) {
        for (int i = 0; i < fs; i++) {
            double t = (double)(f * fs + i) / 48000.0;
            opus_int16 v = (opus_int16)(16000.0 * sin(2.0 * 3.141592653589793 * 440.0 * t));
            i16_in[i * ch] = v;
            if (ch == 2) i16_in[i * ch + 1] = v;
        }
        int nb = opus_encode(enc, i16_in, fs, pkt, sizeof(pkt));
        if (nb <= 0) return 5;
        opus_uint32 er = 0, dr = 0;
        opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
        if (opus_decode(dec, pkt, nb, i16_out, fs, 0) != fs) return 6;
        opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
        if (er != dr) return 7;
    }

    /* 2) i24 */
    opus_encoder_ctl(enc, OPUS_RESET_STATE);
    opus_decoder_ctl(dec, OPUS_RESET_STATE);
    for (int f = 0; f < nf; f++) {
        for (int i = 0; i < fs; i++) {
            double t = (double)(f * fs + i) / 48000.0;
            opus_int32 v = (opus_int32)(4000000.0 * sin(2.0 * 3.141592653589793 * 660.0 * t));
            i24_in[i * ch] = v;
            if (ch == 2) i24_in[i * ch + 1] = v;
        }
        int nb = opus_encode24(enc, i24_in, fs, pkt, sizeof(pkt));
        if (nb <= 0) return 8;
        opus_uint32 er = 0, dr = 0;
        opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
        if (opus_decode24(dec, pkt, nb, i24_out, fs, 0) != fs) return 9;
        opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
        if (er != dr) return 10;
    }

    /* 3) f32 + SNR verification */
    opus_encoder_ctl(enc, OPUS_RESET_STATE);
    opus_decoder_ctl(dec, OPUS_RESET_STATE);
    for (int f = 0; f < nf; f++) {
        for (int i = 0; i < fs; i++) {
            double t = (double)(f * fs + i) / 48000.0;
            float v = (float)(0.5 * sin(2.0 * 3.141592653589793 * 1000.0 * t));
            f32_ref[(f * fs + i) * ch] = v;
            if (ch == 2) f32_ref[(f * fs + i) * ch + 1] = v;
        }
        int nb = opus_encode_float(enc, f32_ref + f * fs * ch, fs, pkt, sizeof(pkt));
        if (nb <= 0) return 11;
        opus_uint32 er = 0, dr = 0;
        opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
        if (opus_decode_float(dec, pkt, nb, f32_dec + f * fs * ch, fs, 0) != fs) return 12;
        opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
        if (er != dr) return 13;
    }
    double sig = 0.0, err_e = 0.0;
    for (int i = 2000; i < 6000; i++) {
        for (int c = 0; c < ch; c++) {
            double r = f32_ref[i * ch + c];
            double d = f32_dec[(i + lookahead) * ch + c];
            sig += r * r;
            err_e += (r - d) * (r - d);
        }
    }
    double snr = 10.0 * log10(sig / (err_e + 1e-12));
    free(enc);
    free(dec);
    if (snr <= 20.0) {
        fprintf(stderr, "ch=%d f32 SNR too low: %.2f dB\n", ch, snr);
        return 14;
    }
    return 0;
}

int main(void) {
    if (check_ch(1) != 0) return 1;
    if (check_ch(2) != 0) return 2;
    printf("C_ABI_I16_I24_F32_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f17_i16_i24_f32")
    ctx.assert_rc(res, 0, "C ABI i16/i24/f32 roundtrip failed")


@register_test(
    "F17_T1_03_c_abi_gain_ctl_4045_survives_reset",
    1,
    ("F17",),
    "OPUS_GET_GAIN_REQUEST (4045) returns set gain (-15), survives OPUS_RESET_STATE, and 4035 returns UNIMPLEMENTED",
)
def test_f17_t1_03_c_abi_gain_ctl_4045_survives_reset(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"

int main(void) {
    /* Compile-time / runtime check on exact RFC/libopus header constants */
    if (OPUS_SET_GAIN_REQUEST != 4034 || OPUS_GET_GAIN_REQUEST != 4045 || OPUS_RESET_STATE != 4028) {
        return 1;
    }
    int err = 0;
    OpusDecoder *dec = opus_decoder_create(48000, 2, &err);
    if (!dec || err != OPUS_OK) return 2;

    if (opus_decoder_ctl(dec, OPUS_SET_GAIN(-15)) != OPUS_OK) return 3;
    opus_int32 g = 0;
    if (opus_decoder_ctl(dec, OPUS_GET_GAIN(&g)) != OPUS_OK || g != -15) {
        fprintf(stderr, "OPUS_GET_GAIN returned %d expected -15\n", g);
        return 4;
    }
    /* Explicit raw ID 4045 check */
    g = 0;
    if (opus_decoder_ctl(dec, 4045, &g) != OPUS_OK || g != -15) return 5;

    /* Reset decoder state: gain MUST survive OPUS_RESET_STATE */
    if (opus_decoder_ctl(dec, OPUS_RESET_STATE) != OPUS_OK) return 6;
    g = 0;
    if (opus_decoder_ctl(dec, OPUS_GET_GAIN(&g)) != OPUS_OK || g != -15) {
        fprintf(stderr, "OPUS_GET_GAIN did not survive OPUS_RESET_STATE: got %d\n", g);
        return 7;
    }

    /* Raw ID 4035 (historical gap) MUST return OPUS_UNIMPLEMENTED (-5) */
    int rc_4035 = opus_decoder_ctl(dec, 4035, &g);
    if (rc_4035 != OPUS_UNIMPLEMENTED) {
        fprintf(stderr, "Request 4035 returned %d, expected OPUS_UNIMPLEMENTED (-5)\n", rc_4035);
        return 8;
    }

    opus_decoder_destroy(dec);
    printf("GAIN_4045_RESET_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f17_gain_4045")
    ctx.assert_rc(res, 0, "OPUS_GET_GAIN (4045) survival across reset failed")


@register_test(
    "F17_T1_04_c_abi_all_ctls_and_multistream_projection",
    1,
    ("F17",),
    "All documented encoder/decoder/generic/multistream(5120/5122)/projection(6001/6003/6005) CTLs succeed",
)
def test_f17_t1_04_c_abi_all_ctls_and_multistream_projection(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <stdlib.h>
#include "opus.h"
#include "opus_multistream.h"
#include "opus_projection.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 2, OPUS_APPLICATION_AUDIO, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 2, &err);
    if (!enc || !dec || err != OPUS_OK) return 1;

    opus_int32 v = 0;
    /* Encoder CTLs */
    if (opus_encoder_ctl(enc, OPUS_SET_APPLICATION(OPUS_APPLICATION_VOIP)) != OPUS_OK) return 2;
    if (opus_encoder_ctl(enc, OPUS_GET_APPLICATION(&v)) != OPUS_OK || v != OPUS_APPLICATION_VOIP) return 3;
    if (opus_encoder_ctl(enc, OPUS_SET_BITRATE(64000)) != OPUS_OK) return 4;
    if (opus_encoder_ctl(enc, OPUS_GET_BITRATE(&v)) != OPUS_OK || v != 64000) return 5;
    if (opus_encoder_ctl(enc, OPUS_SET_MAX_BANDWIDTH(OPUS_BANDWIDTH_SUPERWIDEBAND)) != OPUS_OK) return 6;
    if (opus_encoder_ctl(enc, OPUS_GET_MAX_BANDWIDTH(&v)) != OPUS_OK || v != OPUS_BANDWIDTH_SUPERWIDEBAND) return 7;
    if (opus_encoder_ctl(enc, OPUS_SET_VBR(1)) != OPUS_OK) return 8;
    if (opus_encoder_ctl(enc, OPUS_GET_VBR(&v)) != OPUS_OK || v != 1) return 9;
    if (opus_encoder_ctl(enc, OPUS_SET_BANDWIDTH(OPUS_BANDWIDTH_WIDEBAND)) != OPUS_OK) return 10;
    if (opus_encoder_ctl(enc, OPUS_GET_BANDWIDTH(&v)) != OPUS_OK) return 11;
    if (opus_encoder_ctl(enc, OPUS_SET_COMPLEXITY(7)) != OPUS_OK) return 12;
    if (opus_encoder_ctl(enc, OPUS_GET_COMPLEXITY(&v)) != OPUS_OK || v != 7) return 13;
    if (opus_encoder_ctl(enc, OPUS_SET_INBAND_FEC(1)) != OPUS_OK) return 14;
    if (opus_encoder_ctl(enc, OPUS_GET_INBAND_FEC(&v)) != OPUS_OK || v != 1) return 15;
    if (opus_encoder_ctl(enc, OPUS_SET_PACKET_LOSS_PERC(15)) != OPUS_OK) return 16;
    if (opus_encoder_ctl(enc, OPUS_GET_PACKET_LOSS_PERC(&v)) != OPUS_OK || v != 15) return 17;
    if (opus_encoder_ctl(enc, OPUS_SET_DTX(1)) != OPUS_OK) return 18;
    if (opus_encoder_ctl(enc, OPUS_GET_DTX(&v)) != OPUS_OK || v != 1) return 19;
    if (opus_encoder_ctl(enc, OPUS_SET_VBR_CONSTRAINT(1)) != OPUS_OK) return 20;
    if (opus_encoder_ctl(enc, OPUS_GET_VBR_CONSTRAINT(&v)) != OPUS_OK || v != 1) return 21;
    if (opus_encoder_ctl(enc, OPUS_SET_FORCE_CHANNELS(1)) != OPUS_OK) return 22;
    if (opus_encoder_ctl(enc, OPUS_GET_FORCE_CHANNELS(&v)) != OPUS_OK || v != 1) return 23;
    if (opus_encoder_ctl(enc, OPUS_SET_SIGNAL(OPUS_SIGNAL_MUSIC)) != OPUS_OK) return 24;
    if (opus_encoder_ctl(enc, OPUS_GET_SIGNAL(&v)) != OPUS_OK || v != OPUS_SIGNAL_MUSIC) return 25;
    if (opus_encoder_ctl(enc, OPUS_GET_LOOKAHEAD(&v)) != OPUS_OK || v <= 0) return 26;
    if (opus_encoder_ctl(enc, OPUS_SET_LSB_DEPTH(24)) != OPUS_OK) return 27;
    if (opus_encoder_ctl(enc, OPUS_GET_LSB_DEPTH(&v)) != OPUS_OK || v != 24) return 28;
    if (opus_encoder_ctl(enc, OPUS_SET_EXPERT_FRAME_DURATION(OPUS_FRAMESIZE_20_MS)) != OPUS_OK) return 29;
    if (opus_encoder_ctl(enc, OPUS_GET_EXPERT_FRAME_DURATION(&v)) != OPUS_OK || v != OPUS_FRAMESIZE_20_MS) return 30;
    if (opus_encoder_ctl(enc, OPUS_SET_PREDICTION_DISABLED(1)) != OPUS_OK) return 31;
    if (opus_encoder_ctl(enc, OPUS_GET_PREDICTION_DISABLED(&v)) != OPUS_OK || v != 1) return 32;
    if (opus_encoder_ctl(enc, OPUS_SET_PHASE_INVERSION_DISABLED(1)) != OPUS_OK) return 33;
    if (opus_encoder_ctl(enc, OPUS_GET_PHASE_INVERSION_DISABLED(&v)) != OPUS_OK || v != 1) return 34;
    if (opus_encoder_ctl(enc, OPUS_GET_IN_DTX(&v)) != OPUS_OK) return 35;
    if (opus_encoder_ctl(enc, OPUS_GET_SAMPLE_RATE(&v)) != OPUS_OK || v != 48000) return 36;

    /* Decoder CTLs */
    if (opus_decoder_ctl(dec, OPUS_GET_SAMPLE_RATE(&v)) != OPUS_OK || v != 48000) return 37;
    if (opus_decoder_ctl(dec, OPUS_GET_PITCH(&v)) != OPUS_OK) return 38;
    if (opus_decoder_ctl(dec, OPUS_GET_LAST_PACKET_DURATION(&v)) != OPUS_OK) return 39;
    if (opus_decoder_ctl(dec, OPUS_SET_IGNORE_EXTENSIONS(1)) != OPUS_OK) return 40;
    if (opus_decoder_ctl(dec, OPUS_GET_IGNORE_EXTENSIONS(&v)) != OPUS_OK || v != 1) return 41;
    if (opus_decoder_ctl(dec, OPUS_SET_PHASE_INVERSION_DISABLED(1)) != OPUS_OK) return 42;
    if (opus_decoder_ctl(dec, OPUS_GET_PHASE_INVERSION_DISABLED(&v)) != OPUS_OK || v != 1) return 43;

    /* Multistream GET_ENCODER_STATE (5120) / GET_DECODER_STATE (5122) */
    unsigned char map[2] = {0, 1};
    OpusMSEncoder *mse = opus_multistream_encoder_create(48000, 2, 1, 1, map, OPUS_APPLICATION_AUDIO, &err);
    OpusMSDecoder *msd = opus_multistream_decoder_create(48000, 2, 1, 1, map, &err);
    if (!mse || !msd || err != OPUS_OK) return 44;
    OpusEncoder *sub_e = NULL;
    OpusDecoder *sub_d = NULL;
    if (opus_multistream_encoder_ctl(mse, OPUS_MULTISTREAM_GET_ENCODER_STATE(0, &sub_e)) != OPUS_OK || !sub_e) return 45;
    if (opus_multistream_decoder_ctl(msd, OPUS_MULTISTREAM_GET_DECODER_STATE(0, &sub_d)) != OPUS_OK || !sub_d) return 46;
    if (opus_encoder_ctl(sub_e, OPUS_GET_SAMPLE_RATE(&v)) != OPUS_OK || v != 48000) return 47;
    if (opus_decoder_ctl(sub_d, OPUS_GET_SAMPLE_RATE(&v)) != OPUS_OK || v != 48000) return 48;

    /* Projection GET_DEMIXING_MATRIX_{GAIN(6001), SIZE(6003), MATRIX(6005)} */
    int st = 0, cp = 0;
    OpusProjectionEncoder *pe = opus_projection_ambisonics_encoder_create(48000, 4, 3, &st, &cp, OPUS_APPLICATION_AUDIO, &err);
    if (!pe || err != OPUS_OK) return 49;
    opus_int32 gain = 0, msz = 0;
    if (opus_projection_encoder_ctl(pe, OPUS_PROJECTION_GET_DEMIXING_MATRIX_GAIN(&gain)) != OPUS_OK) return 50;
    if (opus_projection_encoder_ctl(pe, OPUS_PROJECTION_GET_DEMIXING_MATRIX_SIZE(&msz)) != OPUS_OK || msz <= 0) return 51;
    unsigned char *mat = (unsigned char *)malloc((size_t)msz);
    if (opus_projection_encoder_ctl(pe, OPUS_PROJECTION_GET_DEMIXING_MATRIX(mat, msz)) != OPUS_OK) return 52;

    free(mat);
    opus_projection_encoder_destroy(pe);
    opus_multistream_encoder_destroy(mse);
    opus_multistream_decoder_destroy(msd);
    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec);
    printf("ALL_CTLS_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f17_all_ctls")
    ctx.assert_rc(res, 0, "C ABI all CTLs test failed")


@register_test(
    "F17_T1_05_c_abi_final_range_invariance_10_configs_and_repacketizer",
    1,
    ("F17",),
    "C ABI verifies 10-config final_range invariance, repacketizer, pad/unpad, soft_clip, strerror(0..-7), version",
)
def test_f17_t1_05_c_abi_final_range_invariance_10_configs_and_repacketizer(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    /* 1) opus_strerror(0..-7) & opus_get_version_string() */
    for (int e = 0; e >= -7; e--) {
        const char *s = opus_strerror(e);
        if (!s || strlen(s) == 0) return 1;
    }
    const char *ver = opus_get_version_string();
    if (!ver || strlen(ver) == 0) return 2;

    /* 2) 10-config final_range invariance across 64 Code-0 TOCs */
    const int rates[5] = {8000, 12000, 16000, 24000, 48000};
    OpusDecoder *decs[10];
    int err = 0;
    for (int r = 0; r < 5; r++)
        for (int c = 0; c < 2; c++)
            decs[r * 2 + c] = opus_decoder_create(rates[r], c + 1, &err);
    opus_int16 pcm[5760 * 2];
    for (int t = 0; t < 64; t++) {
        unsigned char pkt[3] = { (unsigned char)(t << 2), 0x3A, 0x91 };
        opus_uint32 ref = 0;
        for (int d = 0; d < 10; d++) {
            if (opus_decode(decs[d], pkt, 3, pcm, 5760, 0) <= 0) return 3;
            opus_uint32 rng = 0;
            opus_decoder_ctl(decs[d], OPUS_GET_FINAL_RANGE(&rng));
            if (d == 0) ref = rng;
            else if (rng != ref) return 4;
        }
    }
    for (int d = 0; d < 10; d++) opus_decoder_destroy(decs[d]);

    /* 3) Repacketizer + pad/unpad + soft_clip */
    OpusRepacketizer *rp = opus_repacketizer_create();
    unsigned char p[5] = { 0xF8, 1, 2, 3, 4 };
    if (opus_repacketizer_cat(rp, p, 5) != OPUS_OK) return 5;
    if (opus_repacketizer_cat(rp, p, 5) != OPUS_OK) return 6;
    unsigned char out[64];
    opus_int32 n = opus_repacketizer_out(rp, out, sizeof(out));
    opus_repacketizer_destroy(rp);
    if (n <= 0) return 7;
    if (opus_packet_pad(out, n, n + 20) != OPUS_OK) return 8;
    if (opus_packet_unpad(out, n + 20) != n) return 9;

    float fp[8] = { -2.5f, -1.2f, -0.5f, 0.0f, 0.5f, 1.2f, 2.5f, 0.1f };
    float mem[1] = { 0.0f };
    opus_pcm_soft_clip(fp, 8, 1, mem);
    for (int i = 0; i < 8; i++) {
        if (!isfinite(fp[i]) || fp[i] < -1.0f || fp[i] > 1.0f) return 10;
    }
    printf("C_ABI_FR_REPACK_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f17_fr_repack")
    ctx.assert_rc(res, 0, "C ABI final_range invariance & repacketizer test failed")


@register_test(
    "F17_T2_01_c_abi_null_pointer_validation_no_crash",
    2,
    ("F17",),
    "Passing NULL pointers to C ABI entrypoints and GET_* CTLs returns negative error codes without crash/unwind",
)
def test_f17_t2_01_c_abi_null_pointer_validation_no_crash(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_AUDIO, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    if (!enc || !dec || err != OPUS_OK) return 1;

    opus_int16 pcm[960] = {0};
    unsigned char pkt[64] = {0xF8, 1, 2, 3};
    unsigned char toc = 0;
    const unsigned char *frames[48];
    opus_int16 sizes[48];
    int poff = 0;

    if (opus_encoder_init(NULL, 48000, 1, OPUS_APPLICATION_AUDIO) != OPUS_BAD_ARG) return 2;
    if (opus_decoder_init(NULL, 48000, 1) != OPUS_BAD_ARG) return 3;
    if (opus_encoder_ctl(NULL, OPUS_RESET_STATE) != OPUS_BAD_ARG) return 4;
    if (opus_decoder_ctl(NULL, OPUS_RESET_STATE) != OPUS_BAD_ARG) return 5;
    if (opus_encode(NULL, pcm, 960, pkt, sizeof(pkt)) != OPUS_BAD_ARG) return 6;
    if (opus_encode(enc, NULL, 960, pkt, sizeof(pkt)) != OPUS_BAD_ARG) return 7;
    if (opus_encode(enc, pcm, 960, NULL, sizeof(pkt)) != OPUS_BAD_ARG) return 8;
    if (opus_decode(NULL, pkt, 4, pcm, 960, 0) != OPUS_BAD_ARG) return 9;
    if (opus_decode(dec, pkt, 4, NULL, 960, 0) != OPUS_BAD_ARG) return 10;
    if (opus_packet_parse(NULL, 4, &toc, frames, sizes, &poff) != OPUS_BAD_ARG) return 11;
    if (opus_packet_parse(pkt, 4, &toc, frames, NULL, &poff) != OPUS_BAD_ARG) return 12;

    /* GET_* CTLs with NULL output pointer */
    if (opus_encoder_ctl(enc, OPUS_GET_BITRATE((opus_int32 *)NULL)) != OPUS_BAD_ARG) return 13;
    if (opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE((opus_uint32 *)NULL)) != OPUS_BAD_ARG) return 14;
    if (opus_decoder_ctl(dec, OPUS_GET_GAIN((opus_int32 *)NULL)) != OPUS_BAD_ARG) return 15;
    if (opus_decoder_ctl(dec, OPUS_GET_SAMPLE_RATE((opus_int32 *)NULL)) != OPUS_BAD_ARG) return 16;

    /* Repacketizer NULL guards */
    if (opus_repacketizer_cat(NULL, pkt, 4) != OPUS_BAD_ARG) return 17;
    if (opus_repacketizer_out_range(NULL, 0, 1, pkt, sizeof(pkt)) != OPUS_BAD_ARG) return 18;

    /* soft_clip NULL guards must not crash */
    float mem[1] = {0.0f};
    opus_pcm_soft_clip(NULL, 10, 1, mem);

    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec);
    printf("NULL_VALIDATION_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f17_null_validation")
    ctx.assert_rc(res, 0, "C ABI NULL pointer validation failed or crashed")


@register_test(
    "F17_T2_02_c_abi_cve_2013_0899_padding_overflow",
    2,
    ("F17",),
    "C ABI rejects exact 16,909,318-byte CVE-2013-0899 packet with OPUS_INVALID_PACKET (-4)",
)
def test_f17_t2_02_c_abi_cve_2013_0899_padding_overflow(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "opus.h"

int main(void) {
    const opus_int32 PACKETSIZE = 16909318;
    unsigned char *in = (unsigned char *)malloc((size_t)PACKETSIZE);
    opus_int16 *out = (opus_int16 *)calloc(5760 * 2, sizeof(opus_int16));
    if (!in || !out) return 1;
    in[0] = 0xff;
    in[1] = 0x41;
    memset(in + 2, 0xff, (size_t)(PACKETSIZE - 3));
    in[PACKETSIZE - 1] = 0x0b;

    int err = 0;
    OpusDecoder *dec = opus_decoder_create(48000, 2, &err);
    if (!dec || err != OPUS_OK) return 2;
    int rc = opus_decode(dec, in, PACKETSIZE, out, 5760, 0);
    opus_decoder_destroy(dec);
    free(in);
    free(out);
    if (rc != OPUS_INVALID_PACKET) {
        fprintf(stderr, "Expected OPUS_INVALID_PACKET (-4), got %d\n", rc);
        return 3;
    }
    printf("C_ABI_CVE_2013_0899_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f17_cve_2013_0899")
    ctx.assert_rc(res, 0, "C ABI CVE-2013-0899 test failed")


@register_test(
    "F17_T2_03_c_abi_out_of_range_ctls_and_unknown_request",
    2,
    ("F17",),
    "Out-of-range CTL values return OPUS_BAD_ARG (-1) and unknown request IDs return OPUS_UNIMPLEMENTED (-5)",
)
def test_f17_t2_03_c_abi_out_of_range_ctls_and_unknown_request(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_AUDIO, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    if (!enc || !dec || err != OPUS_OK) return 1;

    if (opus_decoder_ctl(dec, OPUS_SET_GAIN(-32769)) != OPUS_BAD_ARG) return 2;
    if (opus_decoder_ctl(dec, OPUS_SET_GAIN(32768))  != OPUS_BAD_ARG) return 3;
    if (opus_encoder_ctl(enc, OPUS_SET_BITRATE(499))    != OPUS_BAD_ARG) return 4;
    if (opus_encoder_ctl(enc, OPUS_SET_BITRATE(512001)) != OPUS_BAD_ARG) return 5;
    if (opus_encoder_ctl(enc, OPUS_SET_COMPLEXITY(-1))  != OPUS_BAD_ARG) return 6;
    if (opus_encoder_ctl(enc, OPUS_SET_COMPLEXITY(11))  != OPUS_BAD_ARG) return 7;
    if (opus_encoder_ctl(enc, OPUS_SET_PACKET_LOSS_PERC(-1))  != OPUS_BAD_ARG) return 8;
    if (opus_encoder_ctl(enc, OPUS_SET_PACKET_LOSS_PERC(101)) != OPUS_BAD_ARG) return 9;
    if (opus_encoder_ctl(enc, OPUS_SET_LSB_DEPTH(7))  != OPUS_BAD_ARG) return 10;
    if (opus_encoder_ctl(enc, OPUS_SET_LSB_DEPTH(25)) != OPUS_BAD_ARG) return 11;

    if (opus_encoder_ctl(enc, 99999) != OPUS_UNIMPLEMENTED) return 12;
    if (opus_decoder_ctl(dec, 99999) != OPUS_UNIMPLEMENTED) return 13;
    if (opus_encoder_ctl(enc, OPUS_UNIMPLEMENTED) != OPUS_UNIMPLEMENTED) return 14;
    if (opus_decoder_ctl(dec, OPUS_UNIMPLEMENTED) != OPUS_UNIMPLEMENTED) return 15;

    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec);
    printf("C_ABI_BAD_CTLS_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f17_bad_ctls")
    ctx.assert_rc(res, 0, "C ABI out-of-range CTL / unknown request test failed")


@register_test(
    "F17_T2_04_c_abi_negative_and_tiny_lengths_and_gh491",
    2,
    ("F17",),
    "Negative/tiny lengths, GH-491 overflow, and invalid decode args return errors without touching guard sentinels",
)
def test_f17_t2_04_c_abi_negative_and_tiny_lengths_and_gh491(ctx: TestContext) -> None:
    c_src = r"""
#include <limits.h>
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc8 = opus_encoder_create(8000, 1, OPUS_APPLICATION_AUDIO, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    if (!enc8 || !dec || err != OPUS_OK) return 1;

    opus_int16 pcm_in[160] = {0};
    unsigned char out_pkt[64];
    memset(out_pkt, 0xCC, sizeof(out_pkt));

    /* GH-491 overflow */
    if (opus_encode(enc8, pcm_in, 1073741864, out_pkt, sizeof(out_pkt)) != OPUS_BAD_ARG) return 2;
    /* Zero and negative max_data_bytes */
    if (opus_encode(enc8, pcm_in, 160, out_pkt, 0) != OPUS_BAD_ARG) return 3;
    if (opus_encode(enc8, pcm_in, 160, out_pkt, -1) != OPUS_BAD_ARG) return 4;
    for (size_t i = 0; i < sizeof(out_pkt); i++) {
        if (out_pkt[i] != 0xCC) return 5;
    }

    /* Decode with sentinel guards before & after buffer */
    opus_int16 guard_pcm[16 + 960 + 16];
    for (size_t i = 0; i < sizeof(guard_pcm)/sizeof(guard_pcm[0]); i++) guard_pcm[i] = 0x5A5A;
    opus_int16 *pcm_out = guard_pcm + 16;
    unsigned char pkt[4] = { 0xF8, 1, 2, 3 };

    if (opus_decode(dec, pkt, -1, pcm_out, 960, 0) != OPUS_BAD_ARG) return 6;
    if (opus_decode(dec, pkt, INT_MIN, pcm_out, 960, 0) != OPUS_BAD_ARG) return 7;
    if (opus_decode(dec, pkt, 4, pcm_out, 0, 0) != OPUS_BAD_ARG) return 8;
    if (opus_decode(dec, pkt, 4, pcm_out, -1, 0) != OPUS_BAD_ARG) return 9;
    if (opus_decode(dec, NULL, 0, pcm_out, 122, 0) != OPUS_BAD_ARG) return 10;
    if (opus_decode(dec, pkt, 4, pcm_out, 960, -1) != OPUS_BAD_ARG) return 11;
    if (opus_decode(dec, pkt, 4, pcm_out, 960, 2) != OPUS_BAD_ARG) return 12;

    for (int i = 0; i < 16; i++) {
        if (guard_pcm[i] != 0x5A5A || guard_pcm[16 + 960 + i] != 0x5A5A) return 13;
    }
    opus_encoder_destroy(enc8);
    opus_decoder_destroy(dec);
    printf("C_ABI_NEG_TINY_GH491_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f17_neg_tiny_gh491")
    ctx.assert_rc(res, 0, "C ABI negative/tiny lengths & GH-491 guard test failed")


@register_test(
    "F17_T2_05_c_abi_no_unwinding_and_destroy_null_safe",
    2,
    ("F17",),
    "Calling all 7 opus_*_destroy(NULL) functions is a clean no-op with zero crash",
)
def test_f17_t2_05_c_abi_no_unwinding_and_destroy_null_safe(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"
#include "opus_multistream.h"
#include "opus_projection.h"

int main(void) {
    opus_encoder_destroy(NULL);
    opus_decoder_destroy(NULL);
    opus_repacketizer_destroy(NULL);
    opus_multistream_encoder_destroy(NULL);
    opus_multistream_decoder_destroy(NULL);
    opus_projection_encoder_destroy(NULL);
    opus_projection_decoder_destroy(NULL);
    printf("DESTROY_NULL_SAFE_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f17_destroy_null")
    ctx.assert_rc(res, 0, "C ABI destroy(NULL) safety test failed")
