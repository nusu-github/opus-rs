# Project: opus-rs — Verified Pure-Rust Opus Codec & Opus-Tools (Option R1)

**Authoritative User Request**: `/home/antigravity/nusu-github/opus-rs/.agents/teamwork/ORIGINAL_REQUEST.md`
**Upstream C References**:
- `xiph/opus@main` (`de57d4903d224102243cb94f52cd1b4f50417779`, local repo `main`)
- `xiph/opus-tools@master` (`41105874ca3003e179404d2d81b6b30cc0cf5242`) + sibling Xiph specs (`libogg`, `libopusenc`, `opusfile`)
- Base Rust Port: `nusu-github/opus-rs` PR #1 (`origin/feat/safe-rust-opus` @ `1efddd786623bb3227cda511cb2254abbab039ce`, based on `503d81b1`)
**Formal Verification Stack (Option R1 — Mandatory)**:
- **Rust + Verus** (`release/0.2026.11.29.f823b28`, bundled Z3 `4.16.0`, `rustc 1.100.0`, `verus --compile`): Q1 adversarial parsers/state machines (`0 unsafe`, 0-gap), Q2 integer/fixed-point SIMD (`Vec8I32` 8-op TCB, 0-gap), Q3 FP memory/bounds safety & `0 panic_bounds_check` (`Vec8F32` 9–10-op TCB, 0-gap).
- **Lean 4 (`v4.36.0`) + `Mathlib` (`v4.36.0`) + `lean-dojo/FloatLib` (`v4.3.0`, narrow selective imports only)**: Q3 algebraic equivalence (FFT/MDCT/Princen-Bradley), `f32::from_bits(0x...)` hex constant table verification (`Model.ofFields`/`toBits32` vs `Real.cos`/`Real.sin`), concrete `Float32.isFinite`, multi-stage unitary l2/Parseval error scaling, CWRS cardinality & LPC stability. Strictly `[propext, Classical.choice, Quot.sound]`, zero `sorry`.
- **Standalone Gappa (`1.4.1-1`, apt, zero opam)**: Fast (<1s) half-ULP unit proofs for DSP butterflies, MDCT rotations, OLA, pre/de-emphasis, soft-clipper.
- **Strict Numerical & Compilation Contracts**: Zero fast-math, explicit FMA (`f32::mul_add` / `_mm256_fmadd_ps` / `_mm256_fmsub_ps` / `_mm256_fnmadd_ps`) in Option R1 SIMD profile (preserving PR #1 `force-scalar` for scalar C bit-exact parity), `-mfpmath=sse`, `-ffp-contract=off` on C reference, `MXCSR = 0x00001f80`, `objdump -d` gate (`0 panic_bounds_check` in hot verified loops, exact FMA counts), zero `sorry`/`admit`/`assume`, `unsafe`/`external_body` strictly isolated to `simd_i32.rs`, `simd_f32.rs`, and thin `ffi.rs`.

---

## Architecture

```text
                       ┌─────────────────────────────────────────────┐
                       │      crates/opus-tools (4 CLI binaries)     │
                       │    opusenc | opusdec | opusinfo | opusrtp   │
                       └───────────┬─────────────────────┬───────────┘
                                   │                     │
                     ┌─────────────▼───────────┐   ┌─────▼──────────┐
                     │   crates/opus-dsp-util  │   │ crates/opus-rtp│
                     │ resampler, downmix,     │   │ RFC 7587/3550  │
                     │ 4th-order TPDF dither,  │   │ pure-Rust pcap │
                     │ WAV/AIFF/FLAC/raw I/O   │   │ + Verus Q1     │
                     └─────────────┬───────────┘   └─────┬──────────┘
                                   │                     │
                     ┌─────────────▼─────────────────────▼──────────┐
                     │            crates/ogg-opus                   │
                     │ RFC 7845 + 8486 OpusHead/OpusTags/Picture    │
                     │ Granule/Pre-skip/End-trim/Bisection Seek     │
                     │ Pure-Rust libopusenc & opusfile + Verus Q1   │
                     └─────────────┬─────────────────────┬──────────┘
                                   │                     │
                     ┌─────────────▼───────────┐         │
                     │     crates/ogg-core     │         │
                     │ RFC 3533 Ogg framing,   │         │
                     │ CRC32 (0x04c11db7),     │         │
                     │ lacing, sync + Verus Q1 │         │
                     └─────────────────────────┘         │
                                                         │
┌────────────────────────────────────────────────────────▼───────────────────┐
│        opus-rs (Single #![no_std]+alloc Core Codec Crate + C ABI)          │
│  - Q4 Thin extern "C" ABI (rust/src/ffi.rs): libopus drop-in static/cdylib │
│  - Q1 Verus-Verified Parsers & Entropy: TOC/packet, repacketizer,          │
│       extensions (ID 0..127), Range Coder (ec_enc/ec_dec), CWRS, alloc     │
│  - Q2 Verus-Verified Integer SIMD: rust/src/simd_i32.rs (Vec8I32 8-op TCB) │
│       SILK fixed/float, LPC/NLSF, resampler, NSQ, PLC, VAD, stereo, DTX    │
│  - Q3 Verus+Lean4+Gappa FP DSP: rust/src/simd_f32.rs (Vec8F32 FMA TCB),    │
│       CELT MDCT/KissFFT/PFA, hex f32::from_bits tables, bands/PVQ, QEXT    │
│  - Top-level OpusEncoder/Decoder, Hybrid, Multistream, Projection (1..12), │
│       Custom Modes, DNN (DRED / Deep PLC / OSCE), WASM support             │
│  - Local subcrates: rust/math (opus-math), weights-deep-plc, weights-dred  │
└────────────────────────────────────────────────────────────────────────────┘
         ▲                         ▲                          ▲
   [proofs/verus/]           [proofs/gappa/]            [proofs/lean/]
   Tier-1: verus --compile   Tier-1: gappa 1.4.1        Tier-2: Lean 4 v4.36.0
   + objdump -d + MXCSR      (<0.5s half-ULP)           + Mathlib + FloatLib v4.3.0
```

---

## Code Layout

```text
/home/antigravity/nusu-github/opus-rs/
├── Cargo.toml                     # Cargo workspace root (members: rust/, crates/*, rust/math, rust/weights-*)
├── PROJECT.md                     # Living global architecture & milestone status (this file)
├── SPECS.md                       # Option R1 Phase 0 frozen mathematical & numerical specs
├── TEST_INFRA.md                  # E2E Testing Track design & coverage plan
├── TEST_READY.md                  # E2E Testing Track completion signal
├── COPYING & LICENSES/            # Preserved BSD-3-Clause (Xiph) & MIT (mousiki/pion/libm) licenses
├── rust/                          # Core opus-rs single #![no_std]+alloc crate (+ thin extern "C" ABI)
│   ├── Cargo.toml                 # opus-rs crate manifest (cdylib/staticlib feature, force-scalar, simd, etc.)
│   ├── src/
│   │   ├── lib.rs                 # #![no_std], #![deny(unsafe_code)] (ONLY simd_i32/simd_f32/ffi allow unsafe)
│   │   ├── simd_i32.rs            # Q2 minimal Vec8I32 TCB (8 external_body ops, ~8 unsafe lines)
│   │   ├── simd_f32.rs            # Q3 minimal Vec8F32 TCB (9-10 explicit-FMA external_body ops)
│   │   ├── ffi.rs                 # Q4 thin extern "C" libopus ABI boundary (centralized validation)
│   │   ├── verified/              # Q1/Q2 Verus-verified core modules (verus --compile, 0 unsafe)
│   │   ├── verified_fp/           # Q3 Verus-verified FP memory/bounds kernels (verus --compile)
│   │   ├── packet.rs, repacketizer.rs, extensions.rs, opus_encoder.rs, opus_decoder.rs, ...
│   │   ├── celt/                  # CELT float+fixed+QEXT+PFA, hex f32::from_bits twiddle/window tables
│   │   ├── silk/                  # SILK float+fixed encoder/decoder, LPC, NLSF, resampler, PLC, VAD, CNG
│   │   ├── osce/                  # OSCE (LACE/NoLACE/BBWE)
│   │   └── bin/                   # opus_rs_oracle, opus_rs_bench, dred_vectors
│   ├── math/                      # opus-math (#![no_std], #![forbid(unsafe_code)] libm fork)
│   ├── weights-deep-plc/          # Deep PLC weight loader/generator
│   ├── weights-dred/              # DRED weight loader/generator
│   └── tests/                     # Core codec integration & C-oracle tests (+ updated de57d49 fixtures)
├── crates/
│   ├── ogg-core/                  # #![no_std]+alloc, #![forbid(unsafe_code)], RFC 3533 + Verus Q1 proofs
│   ├── ogg-opus/                  # #![forbid(unsafe_code)], RFC 7845/8486, libopusenc & opusfile eq. + Verus Q1
│   ├── opus-rtp/                  # #![forbid(unsafe_code)], RFC 7587/3550, pure-Rust pcap, UDP + Verus Q1
│   ├── opus-dsp-util/             # #![forbid(unsafe_code)], resampler, downmix, 4th-order dither, WAV/AIFF/FLAC/raw
│   └── opus-tools/                # #![forbid(unsafe_code)], binaries: opusenc, opusdec, opusinfo, opusrtp
├── proofs/
│   ├── verus/                     # Verus proof drivers & cross-crate verification targets
│   ├── gappa/                     # Standalone Gappa 1.4.1 half-ULP proof scripts (*.g)
│   └── lean/                      # Lean 4 v4.36.0 + Mathlib + FloatLib v4.3.0 project (narrow imports!)
├── scripts/
│   ├── ci_tier1.sh                # Option R1 Tier-1 gate (verus --compile + gappa + objdump -d + MXCSR + tests)
│   ├── ci_tier2.sh                # Option R1 Tier-2 gate (lake build + #print axioms + hex table sync)
│   └── audit_option_r1.sh         # Anti-cheat soundness & unsafe/external_body isolation audit
├── e2e/                           # Opaque-box E2E Testing Track (Tiers 1-4 + Tier 5 adversarial)
└── [upstream C xiph/opus dirs]    # Kept intact as reproducible independent C reference oracle & benchmark baseline
```

---

## Feature Inventory

Every feature discovered across Survey 1–3, Option R1, and the Autonomous Mandate is assigned a Milestone (zero unassigned):

| # | Feature | Description | Milestone | Source |
|---|---------|-------------|-----------|--------|
| F01 | Option R1 Toolchain & Oracles | Provision Verus `0.2026.11.29` (Z3 `4.16.0`, `rustup 1.100.0`), Gappa `1.4.1`, Lean 4 `v4.36.0` + Mathlib + FloatLib `v4.3.0`, C ref builds (scalar & AVX2+FMA), RFC 8251 vectors, `opus-tools` C ref | M1 | survey_1, r1_tools |
| F02 | PR #1 Base & Workspace Setup | Integrate `origin/feat/safe-rust-opus` (`1efddd78`) onto workspace layout (`#![deny(unsafe_code)]`, `no_std`+`alloc`, license preservation, `crates/*` stubs, `SPECS.md`, golden FNV-1a) | M1 | survey_1, pr1_delta |
| F03 | Upstream `503d81b1..de57d49` Core Delta | Port all 30 core/PLC/DTX/repacketizer/projection commits (incl. 8 CELT PLC, 6 DTX, 1st–12th order HOA projection `423b2ec`/`9bac46c`, `a136e7f`, `f1afc42`, `677070e`) | M1 | pr1_delta |
| F04 | Upstream `503d81b1..de57d49` QEXT/PFA Delta | Port all 6 QEXT/96 kHz/Custom/PFA commits (`93ac0e0`, `387b169`, `5f74436`, `28ff250`, `94c78ac`, `de57d49`) | M1 | pr1_delta, survey_2 |
| F05 | Upstream `503d81b1..de57d49` DNN/WASM Delta | Port all 11 DNN/DRED/Deep PLC/OSCE commits (incl. OSCE/Deep-PLC decoupling `316c675`, SILK PLC from OSCE `2ce024e`, weight/latent/pitch bounds) & preserve WASM | M1 | pr1_delta, survey_2 |
| F06 | Packet TOC, Framing & Padding (Q1 Verus) | RFC 6716 §3 TOC/configs 0..31/codes 0..3/padding/self-delimited + Verus Q1 totality, CVE-2013-0899 non-overflow, frame/sample bounds (`0 unsafe`) | M2 | survey_2, Option R1 |
| F07 | Repacketizer & Extensions (Q1 Verus) | `OpusRepacketizer` (`cat`/`out_range`/`pad`/`unpad`) & padding extensions (`ID 0..127`, `a136e7f`) + Verus Q1 round-trip & frame-index bounds | M2 | survey_2, Option R1 |
| F08 | Range Coder & Laplace (Q1 Verus) | RFC 6716 §4.1 `ec_enc`/`ec_dec`, `tell`, `tell_frac`, `uint`, `icdf`, raw bits, Laplace, `final_range` + Verus Q1 normalization, non-collision, lossless bijection | M2 | survey_2, Option R1 |
| F09 | CELT CWRS/PVQ & Allocation (Q1 Verus) | `cwrs_encode`/`decode`, `clt_compute_allocation`, `bitexact_cos`/`log2tan` + Verus Q1 bijection, `U(N,K)` no-overflow, band/budget bounds | M2 | survey_2, Option R1 |
| F10 | SILK Fixed-Point & Layout Invariants (Q1/Q2) | `LPC_inv_pred_gain` & `NLSF_stabilize` (RFC 8251 §6–§7), shell pulse bounds, `frame_size` overflow (`677070e`), multistream channel layout invariants + Verus proofs | M2 | survey_2, pr1_delta |
| F11 | `Vec8I32` SIMD TCB & Integer Kernels (Q2 Verus) | `rust/src/simd_i32.rs` (8 external_body ops, ~8 unsafe lines) + Verus Q2 AVX2 integer DSP kernels (bit-exact scalar equivalence, `0 panic_bounds_check`, `force-scalar` preserved) | M2 | Option R1, pr1_delta |
| F12 | `Vec8F32` SIMD TCB & FP Kernels (Q3 Verus) | `rust/src/simd_f32.rs` (9–10 explicit-FMA external_body ops) + Verus Q3 AVX2+FMA memory/bounds/termination proofs (`verus --compile`, `0 panic_bounds_check`) | M3 | Option R1 |
| F13 | Hex Constant Tables (`f32::from_bits`) | Convert CELT FFT/MDCT twiddles & Princen-Bradley window to `f32::from_bits(0x...)` hex constants with automated Rust↔Lean bit-identity verifier | M3 | Option R1, pr1_delta |
| F14 | Standalone Gappa `1.4.1` Half-ULP Proofs | `proofs/gappa/*.g`: half-ULP unit proofs for FFT butterflies, MDCT rotation FMA, OLA, pre/de-emphasis, soft-clipper | M3 | Option R1 |
| F15 | Lean 4 + Mathlib + FloatLib `v4.3.0` Proofs | Algebraic FFT/MDCT/Princen-Bradley equivalence, hex table `Real.cos`/`Real.sin` quantization error, `Float32.isFinite`, unitary l2/Parseval scaling up to N=1920/2048, CWRS/LPC theorems (3 axioms only, 0 `sorry`) | M3 | Option R1, r1_tools |
| F16 | Numerical & Disassembly Contracts | Runtime `MXCSR=0x1f80`, explicit-FMA witness, no fast-math, `-mfpmath=sse`, `-ffp-contract=off` C check, `objdump -d` (`0 panic_bounds_check` & exact FMA counts) | M3 | Option R1 |
| F17 | Thin `extern "C"` ABI Layer (Q4) | `rust/src/ffi.rs` (`staticlib`/`cdylib`, full `include/opus*.h` symbols, exact CTL IDs incl. `OPUS_GET_GAIN_REQUEST=4045`, centralized NULL/align/len/alias validation) + C API tests | M4 | survey_2, Option R1 |
| F18 | `ogg-core` (RFC 3533 + Q1 Verus) | Pure-Rust `no_std`+`alloc` `#![forbid(unsafe_code)]` Ogg framing, CRC32 (`0x04c11db7`), lacing (255-multiple `0`), sync/resync, chained/muxed + Verus Q1 CRC/lacing bijection proofs | M5 | survey_3, Option R1 |
| F19 | `ogg-opus` Headers & Tags (RFC 7845/8486 + Q1) | `OpusHead` (Families 0/1/2/3/255, v0/v1 vs v2..15, Ambix, Family 3 Q15 matrix, silent ch 255), `OpusTags` (strict UTF-8, padding/binary suffix, R128, `METADATA_BLOCK_PICTURE`) + Verus Q1 bijection proofs | M5 | survey_3, Option R1 |
| F20 | `ogg-opus` Muxer, Demuxer & Seeking (Q1 Verus) | Pure-Rust `libopusenc` & `opusfile` equivalents: granule/pre-skip/end-trim, 80 ms (3840-sample) pre-roll bisection seek, gapless chaining, gain, soft-clip, downmix + Verus Q1 granule/termination proofs | M5 | survey_3, Option R1 |
| F21 | `opus-rtp` (RFC 7587/3550 + Q1 Verus) | RTP serialize/parse (`V=2`, `P=1`, `X=1`, `CC`), pure-Rust `.pcap` reader (Ethernet/802.1Q/Loopback/SLL + IPv4/6 + UDP), real-time UDP sender, live sniff + Verus Q1 RTP proofs | M5 | survey_3, Option R1 |
| F22 | `opus-dsp-util` (Resampler, Dither, Audio I/O) | Speex-compatible sinc resampler, surround/ambix/discrete downmixers, `wav_permute_matrix` (Verus bijection), 4th-order IIR TPDF dither w/ silence muting, pure-Rust WAV/AIFF/AIFC/FLAC/Ogg-FLAC/raw I/O, ReplayGain->R128, `--save-range` | M6 | survey_3 |
| F23 | `opusenc` CLI | Full `xiph/opus-tools@41105874` CLI parity (rate control, framesize, downmix, ambix/discrete, metadata/pictures, `ENCODER_OPTIONS` filter, 22-CTL `--set-ctl-int`, raw, stdin/stdout) | M6 | survey_3 |
| F24 | `opusdec` CLI | Full `xiph/opus-tools@41105874` CLI parity (`--rate`, `--force-stereo`, `--gain`, `--float`, `--no-dither`, `--force-wav`, `--packet-loss`, `--save-range`, chained streams, `WAVEFORMATEXTENSIBLE`) | M6 | survey_3 |
| F25 | `opusinfo` CLI | Full `xiph/opus-tools@41105874` CLI parity (`-h/-V/-q/-v`, Ogg/Opus/UTF-8/Picture/Family-3 matrix/granule/end-trim/5s mux-delay/hard-CBR validation & stats) | M6 | survey_3 |
| F26 | `opusrtp` CLI | Full `xiph/opus-tools@41105874` CLI parity (UDP/RTP transmit & `--extract <pcap>` / `--sniff` Ogg Opus capture) | M6 | survey_3 |
| F27 | Option R1 2-Tier CI & Anti-Cheat Gates | `scripts/ci_tier1.sh`, `scripts/ci_tier2.sh`, `scripts/audit_option_r1.sh` (Verus, Gappa, Lean `#print axioms`, `objdump -d`, hex table sync, zero `sorry`/`admit`/`assume`, `unsafe` isolation) | M7 | Option R1 |
| F28 | RFC 8251 Vectors, Paired Benchmarks & C Interop | All 12 RFC 8251 vectors × 5 rates × mono/stereo (`Q >= 0.0%` + bit-exact `final_range`), paired AVX2+FMA C-vs-Rust benchmarks (no inner `black_box`), C `opus-tools` interop | M7 | survey_2, Option R1 |
| F29 | Final E2E (Tiers 1–4) & Tier-5 Adversarial | Pass 100% of E2E Testing Track Tiers 1–4 (`TEST_READY.md`) sequentially, followed by Tier-5 Challenger-initiated adversarial coverage hardening | M7 | Project Pattern |

---

## Milestones

| # | Name | Scope | Dependencies | Status | Sub-Orch Conv ID |
|---|------|-------|--------------|--------|------------------|
| M1 | Phase 0: Toolchain, PR #1 Base, Workspace & `de57d49` Sync | F01–F05 | none | DONE (25/25 gates, 120/120 RFC 8251) | `f63dea4270839a17ea0fb1830f68b6f8` |
| M2 | Option R1 Q1/Q2 Verus Proofs & `Vec8I32` SIMD TCB | F06–F11 | M1 | IN_PROGRESS (M2a DONE `7daac03d`; M2b active) | `acee88040f462042192c006d335033c4` (M2b `r2`) |
| M3 | Option R1 Q3 `Vec8F32` SIMD, Hex Tables, Lean 4 & Gappa Proofs | F12–F16 | M1, M2 (serialized on `rust/`) | PLANNED | TBD |
| M4 | Option R1 Q4 Thin `extern "C"` ABI Layer (`libopus` FFI) | F17 | M1, M3 (serialized on `rust/`) | PLANNED | TBD |
| M5 | Verified Container & Transport Stack (`ogg-core`, `ogg-opus`, `opus-rtp`) | F18–F21 | M1 | DONE (M5a `edb5fee8`, M5b `7d2ec121`, M5c `36b9fcd3`, M5d `2c126f55` — 20/20 gates) | `61117a5049c0482e22b5fe4badd6a5ea` |
| M6 | `opus-dsp-util` & All 4 `opus-tools` CLI Binaries | F22–F26 | M5 | IN_PROGRESS (M6a `f95dd6c7` DONE 5/5; M6b active → M6c) | `a3bc2281ed26dbf39bcff12635cb3231` (M6 `r2`) |
| M7 | 2-Tier CI Gates, Benchmarks, Final E2E (Tiers 1–4) & Tier-5 Hardening | F27–F29 | M2, M3, M4, M5, M6, E2E (`TEST_READY.md`) | PLANNED | TBD |
| E2E | E2E Testing Track (Opaque-Box Tiers 1–4 → `TEST_READY.md`) | Opaque-box test infra + Tiers 1–4 covering F01–F28 | none (parallel track) | DONE (383 tests, `TEST_READY.md`) | `ce931cdf423879dd5b20dd4217fc432b` |

---

## Interface Contracts

### 1. `opus-rs` Core Crate (`rust/`) ↔ Downstream Crates (`ogg-opus`, `opus-tools`, `opus-rtp`)
- Public safe Rust API re-exported from `opus_rs`:
  - `OpusEncoder`, `OpusDecoder`, `OpusMSEncoder`, `OpusMSDecoder`, `OpusProjectionEncoder`, `OpusProjectionDecoder`, `OpusRepacketizer`
  - Packet inspection: `opus_packet_parse`, `opus_packet_get_bandwidth`, `opus_packet_get_samples_per_frame`, `opus_packet_get_nb_channels`, `opus_packet_get_nb_frames`, `opus_packet_get_nb_samples`, `opus_packet_has_lbrr`, `opus_packet_pad`, `opus_packet_unpad`, `opus_pcm_soft_clip`
  - Error type: `OpusError` mapping 1:1 to `OPUS_OK (0)` .. `OPUS_ALLOC_FAIL (-7)`
  - Features: `default = []` (Option R1 AVX2+FMA when enabled on x86_64 or runtime dispatch; `force-scalar` preserves bit-exact scalar C parity; `c-abi` enables `extern "C"` exports; `enable_qext`, `fixed_point`, `enable_res24`, `dred`, `deep_plc`, `osce`, `custom_modes`, `pfa`).
  - `opus-rs` core crate MUST compile with `#![no_std]` + `alloc` (`cargo check -p opus-rs --no-default-features`).

### 2. `opus-rs` Q1/Q2/Q3 Verified Kernels ↔ `simd_i32.rs` / `simd_f32.rs` / `proofs/`
- **Unsafe & `external_body` Isolation Contract**:
  - `rust/src/lib.rs` declares `#![deny(unsafe_code)]`.
  - `#[allow(unsafe_code)]` is permitted **ONLY** in `rust/src/simd_i32.rs`, `rust/src/simd_f32.rs`, and `rust/src/ffi.rs` (zero `unsafe` anywhere else in `rust/src/` or `crates/*`).
  - `#[verifier::external_body]` is permitted **ONLY** on the 8 `Vec8I32` primitives (`zero`, `splat`, `add`, `sub`, `mul`, `sra`, `loadu`, `storeu`), the 9–10 `Vec8F32` primitives (`splat`, `add`, `sub`, `mul`, `neg`, `fmadd`, `fmsub`, `fnmadd`, `loadu`, `storeu`), and explicitly audited thin FFI/runtime dispatch shims.
- **Hex Constant Table Contract**:
  - All Q3 verified twiddle/window tables use `f32::from_bits(0xXXXXXXXX_u32)` in Rust, matched bit-for-bit against `FloatLib` `toBits32` constants in `proofs/lean/`.
- **Edition Contract**:
  - Verified crates/modules compiled by `verus --compile` use `edition = "2021"` (or verified compatible edition) and `#![cfg_attr(not(verus_keep_ghost), no_std)]` when verified against bundled `libvstd.rlib`.

### 3. `ogg-core` ↔ `ogg-opus` ↔ `opus-rtp`
- `ogg_core`: `OggPage`, `OggPacket`, `OggSyncState`, `OggStreamState`, `ogg_crc32(&[u8]) -> u32`, `encode_lacing(len) -> Vec<u8>`, `decode_lacing(&[u8]) -> Result<...>`, `OggError`.
- `ogg_opus`: `OpusHead` (parse/serialize, Families `0, 1, 2, 3, 255`), `OpusTags` (parse/serialize, comments, R128 gain, `OpusPictureTag`), `OggOpusEncoder` (pull/writer/callback + chaining + `OpeCtl`), `OggOpusFile` (reader/seekable/unseekable + 80 ms pre-roll bisection + gain + downmix + soft-clip).
- `opus_rtp`: `RtpHeader`, `RtpPacket`, `parse_rtp(&[u8]) -> Result<RtpPacket, RtpError>`, `serialize_rtp(&RtpHeader, &[u8]) -> Vec<u8>`, `PcapReader` (Ethernet/802.1Q/Loopback/SLL + IPv4/IPv6 + UDP), `RtpSender`, `RtpReceiver`.

### 4. `opus-dsp-util` ↔ `opus-tools` CLI Binaries
- `opus_dsp_util`: `SincResampler`, `Downmixer`, `NoiseShapedDither`, `AudioInput` (`WavReader`, `AiffReader`, `FlacReader`, `RawReader`), `AudioOutput` (`WavWriter`, `RawWriter`), `RangeDiagWriter`, `wav_permute_matrix`.
- `opus-tools` binaries (`target/release/{opusenc,opusdec,opusinfo,opusrtp}`): CLI flags, stdout/stderr behavior, and exit codes conforming to `xiph/opus-tools@41105874` man pages and source specifications.

### 5. `opus-rs` Q4 `extern "C"` ABI (`rust/src/ffi.rs`)
- Exports exact C symbols and CTL integer IDs matching `include/opus.h`, `include/opus_defines.h` (including `OPUS_GET_GAIN_REQUEST = 4045`), `include/opus_multistream.h`, `include/opus_projection.h`.
- Centralized boundary validator checks NULL pointers, buffer lengths, channel/rate ranges, and alignment; never unwinds across FFI.

---

## Exclusive Write Ownership Matrix (For Parallel Milestones)

| Milestone | Exclusive Write Paths |
|-----------|----------------------|
| M1 | Root `Cargo.toml`, `SPECS.md`, `rust/` (initial PR #1 integration + `de57d49` sync), `crates/*/Cargo.toml` + `src/lib.rs` stubs, `proofs/lean/lakefile.lean` + `lean-toolchain`, `tools/reference/` |
| M2 | `rust/src/simd_i32.rs`, `rust/src/verified/`, `rust/src/packet.rs`, `rust/src/repacketizer.rs`, `rust/src/extensions.rs`, `rust/src/celt/ent*.rs`, `rust/src/celt/cwrs*.rs`, `rust/src/celt/rate.rs`, `rust/src/silk/*` (Q1/Q2 targets), `proofs/verus/` |
| M3 | `rust/src/simd_f32.rs`, `rust/src/verified_fp/`, `rust/src/celt/{fft_twiddles*,mdct_twiddles*,window*,kiss_fft.rs,mdct.rs,pitch.rs,lpc.rs,math.rs}`, `proofs/gappa/`, `proofs/lean/` |
| M4 | `rust/src/ffi.rs`, `rust/tests/ffi_*.rs` (and `ffi` module hook in `rust/src/lib.rs` coordinated after M1 creates stub `mod ffi;`) |
| M5 | `crates/ogg-core/`, `crates/ogg-opus/`, `crates/opus-rtp/` |
| M6 | `crates/opus-dsp-util/`, `crates/opus-tools/` |
| M7 | `scripts/ci_tier1.sh`, `scripts/ci_tier2.sh`, `scripts/audit_option_r1.sh`, `docs/OPTION_R1_VERIFICATION.md`, final integration/E2E fixes |
| E2E | `TEST_INFRA.md`, `TEST_READY.md`, `e2e/` |
