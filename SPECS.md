# `SPECS.md` — Option R1 Phase 0 Specification Freeze (`opus-rs`)

**Status:** Frozen (Phase 0 / Milestone M1b — F02)  
**Authoritative Request:** `.agents/teamwork/ORIGINAL_REQUEST.md` (Option R1 Reference Architecture)  
**Project Architecture:** `PROJECT.md`

This document freezes the mathematical specifications, formal proof obligations (Q1–Q4), numerical and compiler contracts, Golden FNV-1a (64-bit) checksums, paired AVX2+FMA benchmark protocol, 2-Tier CI verification gates, and NO-GO tool registry for `opus-rs` and its pure-Rust `opus-tools` suite.

---

## 1. Scope, Upstream Baselines & Provisioned Environment

### 1.1 Upstream C & Rust Baselines (Exact Pins)
- **`xiph/opus@main`**: `de57d4903d224102243cb94f52cd1b4f50417779` (local `main` / `origin/main`)
- **`xiph/opus-tools@master`**: `41105874ca3003e179404d2d81b6b30cc0cf5242` (plus sibling Xiph specs: RFC 3533 `libogg`, RFC 7845/8486 `libopusenc`/`opusfile`, RFC 7587 `opusrtp`)
- **Base Pure-Rust Port (`nusu-github/opus-rs` PR #1 `origin/feat/safe-rust-opus`)**: `1efddd786623bb3227cda511cb2254abbab039ce` (originally synced to `xiph/opus@503d81b138d76621aae4b12786e90de48aa8db3a`; full 47-commit delta `503d81b1..de57d49` synced in M1c)
- **RFC 8251 Official Test Vectors**: `/opt/opus-testvectors/opus_newvectors/` (`36` files: `testvector01..12.{bit,dec}` + `testvector01..12m.dec`)
- **License Preservation**: `COPYING` (Xiph BSD-3-Clause), `LICENSE_PLEASE_READ.txt`, `LICENSES/mousiki-MIT.txt`, `LICENSES/pion-MIT.txt`, `rust/math/LICENSE.txt`, `rust/weights-deep-plc/LICENSE`, `rust/weights-dred/LICENSE`

### 1.2 Provisioned Option R1 Toolchain & Host Hardware (Verified in M1a)

| Component | Exact Pinned Version / Commit | Location / Notes |
|---|---|---|
| **CPU / ISA** | `Intel(R) Xeon(R) CPU @ 2.30GHz` (`x86_64`, 2 vCPUs) | `sse`, `sse2`, `sse4_1`, `avx`, `avx2`, `fma`, `bmi1`, `bmi2`, `f16c` |
| **Rust (`rustup`)** | `rustc 1.100.0 (0ef1bc386 2026-11-09)` (`1.100.0-x86_64-unknown-linux-gnu` + `stable`) | `RUSTUP_HOME=/opt/rustup`, `CARGO_HOME=/opt/cargo` |
| **Verus + Bundled Z3** | Verus `0.2026.11.29.f823b28` (`f823b28ad5034dfc7cd88674241558cf543682e0`), Z3 `4.16.0 - 64 bit` | `/opt/verus/`, symlinked at `/usr/local/bin/{verus,rust_verify,cargo-verus}` |
| **Standalone Gappa** | `Gappa 1.4.1` (`apt` `1.4.1-1`, zero opam) | `/usr/bin/gappa` |
| **Lean 4 / Lake** | `Lean 4.36.0` (`611c117bfaf7b7ae1cfcf246ce6fba31e8f509e9`), `Lake 5.0.0-src+611c117`, `elan 4.5.0` | `/usr/local/bin/{elan,lean,lake,leanc,leanchecker}` |
| **Mathlib + FloatLib** | `mathlib4 @ v4.36.0` (`fc4f59e577feb1a4956671bc04ac18aaaf8cd842`), `lean-dojo/FloatLib @ v4.3.0` (`cae852a3ad458573386ec4574c0a46960fb5ac30`) | `proofs/lean/lake-manifest.json` (`9,135` cached `.olean` files) |
| **C Compiler** | `gcc (Ubuntu 13.3.0-6ubuntu2~24.04.1) 13.3.0` | `/usr/bin/gcc` |
| **C Ref Scalar Oracle** | `xiph/opus@de57d49` (`-O2 -DNDEBUG -ffp-contract=off -fno-fast-math -mfpmath=sse -fno-tree-vectorize -DOPUS_DISABLE_INTRINSICS=ON -DOPUS_FAST_MATH=OFF -DOPUS_FLOAT_APPROX=OFF`) | `/opt/opus-ref/build-scalar/{libopus.a,opus_demo,opus_compare,osce_compare}` (149/149 TUs, 0 AVX2/FMA/x87) |
| **C Ref AVX2+FMA Baseline** | `xiph/opus@de57d49` (`-O3 -DNDEBUG -march=native -ffp-contract=off -fno-fast-math -mfpmath=sse`, AVX2+FMA enabled, `-DOPUS_FAST_MATH=OFF -DOPUS_FLOAT_APPROX=OFF`) | `/opt/opus-ref/build-avx2/{libopus.a,opus_demo,opus_compare,osce_compare}` (155/155 TUs, 19 explicit `vfmadd*` in AVX2 intrinsics only, 0 x87) |
| **System Ref Tools** | `libogg-dev`, `libopusfile-dev`, `libopusenc-dev`, `libflac-dev`, `libpcap-dev`, `opus-tools 0.2-1build3` | `/usr/bin/{opusenc,opusdec,opusinfo}` |

---

## 2. 4-Quadrant Mathematical Specifications & Formal Proof Obligations (Q1–Q4)

### Q1 — Adversarial Parsers, Bitstreams & State Machines (`Verus`, `0 unsafe`, 0-gap)
Compiled directly with `verus --compile` from pure Safe Rust (`0 unsafe`, `0 admit`, `0 assume`).

1. **Opus Packet TOC, Framing & Padding (RFC 6716 §3 — M2 `F06`)**:
   - Total pure parser over arbitrary byte slices `&[u8]`.
   - TOC byte decomposition: `config = toc >> 3 ∈ 0..=31`, `s = (toc >> 2) & 1` (`nb_channels = s + 1 ∈ {1, 2}`), `c = toc & 3 ∈ {0, 1, 2, 3}`.
   - Frame count `M ∈ 1..=48`; total packet duration `≤ 120 ms` (`≤ 5760` samples at 48 kHz); self-delimited frame length decoding (`0..=251` 1-byte, `252..=255` 2-byte `4*b1 + b0 ≤ 1275`).
   - Padding length decoding loop guarantees non-overflow (CVE-2013-0899 mitigation), strict termination, and exact error equivalence (`OPUS_INVALID_PACKET`) on EOF/truncation/malformed input.
2. **Repacketizer & Padding Extensions (`ID 0..127`, upstream `a136e7f` — M2 `F07`)**:
   - `OpusRepacketizer` preserves `nb_frames ≤ 48` and total duration `≤ 120 ms` across `cat`, `out_range`, `pad`, and `unpad`.
   - Lossless `pad`/`unpad` round-trip invariant and extension TLV parser termination/bounds safety.
3. **Range Coder & Laplace (RFC 6716 §4.1 — M2 `F08`)**:
   - Normalization invariant: `rng ∈ [2^23, 2^31]` (`0x0080_0000 ..= 0x8000_0000`) after every renormalization step.
   - Non-overlapping cumulative frequency sub-intervals `[fl, fh) ⊆ [0, ft)` with `fl < fh ≤ ft`.
   - Lossless `ec_enc`/`ec_dec` bijection for `uint`, `icdf`, raw bits, and Laplace symbols, preserving bit-exact `final_range`.
4. **CELT CWRS / PVQ & Bit Allocation (M2 `F09`)**:
   - Bijection `cwrs_decode(cwrs_encode(y)) == y` for L1-norm `∑|y_i| = K` and `U(N, K)` no-overflow bounds.
   - `clt_compute_allocation` band and bit-budget non-negativity/bounds; `bitexact_cos` and `bitexact_log2tan` domain invariants.
5. **Container, Transport & Channel-Permutation Parsers (`crates/{ogg-core,ogg-opus,opus-rtp,opus-dsp-util}`, `#![forbid(unsafe_code)]` — M5 `F18`–`F21`, M6 `F22`)**:
   - **RFC 3533 Ogg (`ogg-core`)**: CRC32 polynomial `0x04c1_1db7` (MSB-first, init `0`, final XOR `0`) algebraic GF(2) equivalence; lacing encode/decode bijection (exact 255-multiple trailing `0`); sync/resync termination and page size bounds (`≤ 65307` bytes).
   - **RFC 7845 / 8486 Ogg Opus (`ogg-opus`)**: `OpusHead` parse/serialize bijection for Families `0, 1, 2, 3, 255` (version `0..15` forward-compatibility vs `>= 16` rejection, Ambix channel counts `(l+1)^2 + 2j`, Family 3 column-major `i16` Q15 demixing matrix dimensions, silent channel `255`), `OpusTags` strict UTF-8 and `METADATA_BLOCK_PICTURE` bounds, granule/pre-skip/end-trim monotonicity, and 80 ms (3840-sample) pre-roll bisection seek termination.
   - **RFC 7587 / 3550 RTP (`opus-rtp`)**: RTP header parse/serialize bijection (`V=2`, `P=1` padding bounds, `X=1` extension bounds, `CC ≤ 15`), pure-Rust `.pcap` parser memory/bounds safety.
   - **`wav_permute_matrix` (`opus-dsp-util`)**: Verified channel permutation bijection for 1..=8 channels.

### Q2 — Integer & Fixed-Point SIMD Kernels (`Verus + Vec8I32 TCB`, 0-gap — M2 `F10`–`F11`)
1. **Minimal `Vec8I32` SIMD TCB (`rust/src/simd_i32.rs`)**:
   - Opaque `#[repr(transparent)] pub struct Vec8I32(__m256i)`.
   - Strictly **8** `#[verifier::external_body]` lane-parallel primitives: `zero`, `splat`, `add`, `sub`, `mul`, `sra`, `loadu`, `storeu` (~90 LOC specs, ~8 lines of `unsafe`).
   - `loadu` and `storeu` enforce `requires off + 8 <= slice@.len()`.
2. **SILK Fixed-Point & Integer Kernel Invariants**:
   - `LPC_inv_pred_gain` & `NLSF_stabilize` (RFC 8251 §6–§7): Schur reflection coefficient `|k_i| < 1` stability, strictly increasing separated NLSF grid, `frame_size` non-overflow (`677070e`), shell pulse bounds, and multistream channel layout invariants.
   - **Bit-exact scalar equivalence**: Every `Vec8I32` kernel proves lane-by-lane bit-identical results against its scalar mathematical specification, absence of intermediate accumulator overflow, and `0 panic_bounds_check` in compiled assembly.
   - **`force-scalar` feature preservation**: Non-SIMD scalar path remains selectable for deterministic scalar C parity.

### Q3 — Floating-Point DSP, Numeric Transforms & Hex Tables (`Verus + Lean 4 + Gappa` — M3 `F12`–`F16`)
1. **Memory, Bounds & Termination (`Verus` + `rust/src/simd_f32.rs`, 0-gap)**:
   - Minimal `Vec8F32` TCB: `#[repr(transparent)] pub struct Vec8F32(__m256)` with **9–10** `#[verifier::external_body]` explicit-FMA primitives: `splat`, `add`, `sub`, `mul`, `neg`, `fmadd`, `fmsub`, `fnmadd`, `loadu`, `storeu` (~10–30 lines of `unsafe`), with `requires off + 8 <= slice@.len()` on `loadu`/`storeu`.
   - Verus proves OOB/memory safety, loop termination, and `0 panic_bounds_check` for hot FP kernels in `rust/src/verified_fp/`.
2. **Unit Half-ULP Arithmetic (`Standalone Gappa 1.4.1`, `< 0.5s`)**:
   - Strict IEEE 754 binary32 RNE (`@rnd = float<ieee_32, ne>;`) proofs in `proofs/gappa/*.g` for KissFFT radix-2/3/4/5 butterflies, explicit-FMA MDCT pre/post-rotations, windowing/OLA, pre/de-emphasis IIR filters, and `opus_pcm_soft_clip`.
3. **Algebraic Equivalence, Hex Constant Tables & Multi-Stage Error Scaling (`Lean 4 v4.36.0 + Mathlib + FloatLib v4.3.0`)**:
   - Algebraic equivalence of O(N log N) KissFFT / MDCT / IMDCT (Princen-Bradley perfect reconstruction) to direct DFT/MDCT specifications over `ℝ`/`ℂ`.
   - Bit-exact verification of `f32::from_bits(0xXXXXXXXX_u32)` CELT twiddle & Princen-Bradley window tables via `FloatLib` `Model.ofFields`/`toBits32` against `Mathlib` `Real.cos`/`Real.sin` quantization bounds (`≤ 0.5 ULP` / `< 2^-24`).
   - Concrete `Float32.isFinite` (no NaN/±∞) and unitary `l2`/Parseval multi-stage error recursion scaling across Opus frame sizes (`N = 120, 240, 480, 960, 1920`, and `2048`) with `O(1)` proof size.
   - CWRS cardinality `U(N, K)` and Schur/LPC stability theorems.
   - **Axiom discipline**: Strictly `[propext, Classical.choice, Quot.sound]` only; **0** `sorry`, **0** `sorryAx`, **0** `native_decide` (`Lean.ofReduceBool` / `Lean.trustCompiler`).

### Q4 — C/C++ FFI & Host ABI Boundary (`rust/src/ffi.rs` — M4 `F17`)
- Single `#![no_std]` + `alloc` core crate (`opus-rs`) exposing a thin `extern "C"` ABI behind feature `c-abi` (`staticlib`/`cdylib`).
- Exact C symbol and CTL integer ID parity with `include/opus.h`, `include/opus_defines.h` (including `OPUS_GET_GAIN_REQUEST = 4045`), `include/opus_multistream.h`, and `include/opus_projection.h`.
- Centralized boundary validator checking NULL pointers, buffer lengths, channel/rate/alignment ranges, and non-aliasing preconditions at entry; zero panics crossing FFI.

---

## 3. Mandatory Numerical & Compiler Contracts

1. **Zero Fast-Math (Absolute Prohibition)**:
   - Forbidden in Rust: `fadd_fast`, `fmul_fast`, `fsub_fast`, `fdiv_fast`, `frem_fast`, or any unstable fast-math flags.
   - Forbidden in C reference builds: `-ffast-math`, `-funsafe-math-optimizations`, `-fassociative-math`, `-freciprocal-math`, `-DOPUS_FAST_MATH=ON`, `-DOPUS_FLOAT_APPROX=ON`.
2. **Explicit FMA Only & Contraction Control**:
   - C reference builds MUST compile with `-ffp-contract=off -fno-fast-math -mfpmath=sse` (verified across 149/149 scalar TUs and 155/155 AVX2 TUs in M1a).
   - Rust Option R1 SIMD profile uses explicit FMA only (`f32::mul_add`, `_mm256_fmadd_ps`, `_mm256_fmsub_ps`, `_mm256_fnmadd_ps`) in `simd_f32.rs` / `verified_fp/`.
   - Rust `force-scalar` feature preserves non-FMA scalar arithmetic for deterministic parity with `/opt/opus-ref/build-scalar`.
   - **Runtime FMA Witness Test**: Asserts on `a = f32::from_bits(0x3f80_0001)` (`1 + 2^-23`), `b = f32::from_bits(0x3f7f_ffff)` (`1 - 2^-24` or exact pair `1 + 2^-23`, `1 - 2^-23` in f32 `0x3f800001`, `0x3f7ffffe`, `c = -1.0_f32`) that `f32::mul_add(a, b, c)` produces the exact single-rounded residue while unfused `a * b + c` cancels differently, confirming explicit hardware FMA without unintended contraction.
3. **Strict Single-Precision Evaluation (Zero x87 80-bit)**:
   - `-mfpmath=sse`, `FLT_EVAL_METHOD == 0`, and **`0`** x87 FP instructions (`fld`, `fstp`, `faddp`, `fmulp`, etc.) verified by `objdump -d`.
4. **Strict IEEE 754 Subnormals & Rounding Mode (`MXCSR`)**:
   - Runtime contract requires `MXCSR == 0x00001f80` (Round-to-Nearest-Even, FTZ = 0, DAZ = 0, all 6 FP exceptions masked).
   - Runtime test asserts `(_mm_getcsr() & 0x0000_ffc0) == 0x0000_1f80`.
5. **Machine-Checked Hex Constant Tables (`f32::from_bits(0x...)`)**:
   - Every Q3 verified twiddle/window table in `rust/src/celt/` is written as `f32::from_bits(0xXXXXXXXX_u32)` and automatically cross-checked bit-for-bit against `FloatLib` `toBits32` constants in `proofs/lean/`.
6. **Disassembly Gate (`objdump -d`)**:
   - Verified hot Q1/Q2/Q3 kernel symbols MUST have:
     - **`0`** calls to `panic_bounds_check` (and `0` `panic_index` / `slice_end_index_len_fail`),
     - **exact expected `vfmadd*`/`vfmsub*`/`vfnmadd*` instruction counts** on AVX2+FMA builds,
     - **`0`** x87 80-bit FP instructions,
     - **`0`** `.constprop` constant-folding bypasses on benchmarked kernels.
7. **`unsafe` & `external_body` Strict Isolation**:
   - `rust/src/lib.rs`: `#![no_std]` + `#![deny(unsafe_code)]`.
   - `#[allow(unsafe_code)]` is permitted **ONLY** in `rust/src/simd_i32.rs`, `rust/src/simd_f32.rs`, and `rust/src/ffi.rs` (zero `unsafe` anywhere else in `rust/src/`).
   - All `crates/*` and `rust/math`: `#![forbid(unsafe_code)]`.
   - `#[verifier::external_body]` is permitted **ONLY** on the 8 `Vec8I32` primitives, 9–10 `Vec8F32` primitives, and audited thin FFI/CPUID dispatch shims.
   - **Zero** `admit()` / `assume()` anywhere in `rust/src/`, `crates/`, or `proofs/verus/`.
8. **Verus Edition & `rustc` SIMD Inline Contracts (Empirically Verified in M1a/M1b)**:
   - Verus `0.2026.11.29.f823b28` passes `verus --compile -C opt-level=3 -C target-feature=+avx2,+fma,+bmi2` on **both `--edition=2021` and `--edition=2024`** (M1a verified: `6 verified, 0 errors`, `0 panic_bounds_check`).
   - `opus-rs` preserves PR #1's `edition = "2024"`; all newly scaffolded crates (`crates/{ogg-core,ogg-opus,opus-rtp,opus-dsp-util,opus-tools}`) use `edition = "2021"` to align with `vstd` and avoid edition-2024 closure macro-span edge cases (`verus#3646`).
   - Verified `#![no_std]` crates use `#![cfg_attr(not(verus_keep_ghost), no_std)]` + `[lints.rust] unexpected_cfgs = { level = "warn", check-cfg = ['cfg(verus_keep_ghost)'] }` so both `cargo check --no-default-features` and `verus --compile --edition=2021` succeed with 0 warnings.
   - `rustc 1.100+` forbids combining `#[inline(always)]` with `#[target_feature(enable = "avx2")]`: compile hot AVX2+FMA verified crates with crate-wide `-C target-feature=+avx2,+fma,+bmi2` when using `#[inline(always)]`, or use `#[inline]` with runtime CPUID dispatch.
9. **Narrow Lean `FloatLib v4.3.0` Imports & Tactic Policy**:
   - **FORBIDDEN**: `import FloatLib` (1,694 files) and `lake build FloatLib`.
   - **MANDATORY**: Narrow selective imports only:
     - Tier A (44 transitive files): `FloatLib.Floats.Formats.BinaryInterchange.Model.Fields.Proof`, `FloatLib.Floats.Formats.BinaryInterchange.Model.RealSemantics`, `FloatLib.Floats.Formats.IEEE754.Native.Model`
     - Tier B (when configured `Binary32` / `toBits32` / `Configured.Real` is needed in M3): `FloatLib.Floats.Formats.IEEE754.Native` (288 files) or `FloatLib.Floats.Formats.BinaryInterchange.Configured.Real` (355 files).
   - Use `decide +kernel` (NEVER `native_decide`).
   - Invoke bare `env --chdir=proofs/lean lake build` (Lake `5.0.0` does not accept `-j`).

---

## 4. Golden FNV-1a (64-bit) Checksums & RFC 8251 Conformance Matrix

### 4.1 Hash Specification & Oracle Invocations
- **Algorithm**: 64-bit FNV-1a over the raw decoded S16LE interleaved PCM byte stream:
  - `offset_basis = 0xcbf29ce484222325_u64`
  - `prime = 0x100000001b3_u64`
  - Per byte `b`: `h = (h ^ u64::from(b)).wrapping_mul(prime)`
- **Input Vectors**: `/opt/opus-testvectors/opus_newvectors/testvector01.bit` .. `testvector12.bit`
- **Scalar C Reference**: `/opt/opus-ref/build-scalar/opus_demo -d 48000 <1|2> -ignore_extensions <vec>.bit <out>.pcm`
- **AVX2+FMA C Reference**: `/opt/opus-ref/build-avx2/opus_demo -d 48000 <1|2> -ignore_extensions <vec>.bit <out>.pcm`
- **Range Coder Integrity**: `0` per-frame `final_range` mismatches across all 24 scalar and 24 AVX2 decodes.
- **Perceptual Quality (`opus_compare`)**: 24/24 pass — Mono avg `97.4083%` (vs `m.dec`), Stereo avg `99.7000%` (vs `.dec`) for both Scalar and AVX2.

### 4.2 Complete 24-Row Golden Table (48 kHz S16LE, `-ignore_extensions`)

#### A. 48 kHz Mono (`-d 48000 1 -ignore_extensions`)

| Vector | Bytes | Scalar C Ref FNV-1a (64-bit) | AVX2+FMA C Ref FNV-1a (64-bit) | Scalar == AVX2 | Max `\|Δs16\|` | Diff Samples | `Q` (`.dec`) | `Q` (`m.dec`) |
|---|---:|---|---|:---:|---:|---:|---:|---:|
| `testvector01` | `2830080` | `0x88bf05a409220e6e` | `0x0c577344b5e4b47e` | No | `1` | `56` | fail* | `98.2%` |
| `testvector02` | `2402880` | `0x15f959f97260e086` | `0x15f959f97260e086` | **Yes** | `0` | `0` | `96.2%` | `96.2%` |
| `testvector03` | `2031360` | `0xa97a51247684aa2a` | `0xa97a51247684aa2a` | **Yes** | `0` | `0` | `96.7%` | `96.7%` |
| `testvector04` | `2556480` | `0x60e5f0434845cc9d` | `0x60e5f0434845cc9d` | **Yes** | `0` | `0` | `96.5%` | `96.5%` |
| `testvector05` | `2608320` | `0x793d87015562b5fa` | `0xc44e4c6ec34f9671` | No | `1` | `1` | fail* | `96.3%` |
| `testvector06` | `2401920` | `0xa038ab148ed9a286` | `0x2acbbd67e31c0815` | No | `1` | `7` | fail* | `96.3%` |
| `testvector07` | `2170080` | `0x92f9ea9720b5eec8` | `0x7d1ebd17de6b5075` | No | `1` | `12` | fail* | `98.1%` |
| `testvector08` | `2620320` | `0x6bb865d71fe6156e` | `0x3d87c12fa42ae87d` | No | `1` | `25` | fail* | `96.6%` |
| `testvector09` | `2647200` | `0xb68160c5fdb0c519` | `0xa85a94c4194262f5` | No | `1` | `14` | fail* | `98.1%` |
| `testvector10` | `3072960` | `0x0894279e852d081d` | `0x03ac877522a28069` | No | `1` | `2` | `97.8%` | `97.8%` |
| `testvector11` | `2881920` | `0xc36e510400b05536` | `0xa98844211f424e1e` | No | `1` | `134` | `93.5%` | `98.5%` |
| `testvector12` | `2557440` | `0xc5be6b690e6cb7aa` | `0xc5be6b690e6cb7aa` | **Yes** | `0` | `0` | `99.6%` | `99.6%` |

*\*Note: For stereo-encoded vectors decoded as mono, `testvectorXX.dec` is the stereo reference while `testvectorXXm.dec` is the official mono reference (RFC 8251 / `tests/run_vectors.sh` lines 90–94). AVX2 `Q` scores matched Scalar `Q` scores identically to 0.1% on all 12 mono vectors.*

#### B. 48 kHz Stereo (`-d 48000 2 -ignore_extensions`)

| Vector | Bytes | Scalar C Ref FNV-1a (64-bit) | AVX2+FMA C Ref FNV-1a (64-bit) | Scalar == AVX2 | Max `\|Δs16\|` | Diff Samples | `Q` (`.dec`) | `Q` (`m.dec`) |
|---|---:|---|---|:---:|---:|---:|---:|---:|
| `testvector01` | `5660160` | `0x8d6bb8fe96582c8e` | `0xb9515feeddaae043` | No | `1` | `125` | `99.6%` | `66.3%` |
| `testvector02` | `4805760` | `0x5eac01cccc93301c` | `0x5eac01cccc93301c` | **Yes** | `0` | `0` | `100.0%` | `100.0%` |
| `testvector03` | `4062720` | `0x9c7f7e103fca8b5f` | `0x9c7f7e103fca8b5f` | **Yes** | `0` | `0` | `100.0%` | `100.0%` |
| `testvector04` | `5112960` | `0xf24e9c3a21a8902d` | `0xf24e9c3a21a8902d` | **Yes** | `0` | `0` | `100.0%` | `100.0%` |
| `testvector05` | `5216640` | `0xa35a4ceba0ab810c` | `0xc980ffb202833c65` | No | `1` | `1` | `99.6%` | `33.4%` |
| `testvector06` | `4803840` | `0x5d57c9a98bbca9c5` | `0x05b01435f5b10850` | No | `1` | `7` | `99.5%` | `45.0%` |
| `testvector07` | `4340160` | `0xf84c72f5f2a89247` | `0x6b251366a89d068b` | No | `1` | `26` | `99.6%` | fail* |
| `testvector08` | `5240640` | `0x52a949d95eb1d7ee` | `0x78d129b66501f8ee` | No | `1` | `38` | `99.6%` | `13.2%` |
| `testvector09` | `5294400` | `0x52c1eedf5bb21b69` | `0x1a035ca78fc0ab41` | No | `1` | `40` | `99.6%` | `40.7%` |
| `testvector10` | `6145920` | `0xb1b88a273ef77834` | `0x24d29de54b311e00` | No | `1` | `6` | `99.6%` | `99.6%` |
| `testvector11` | `5763840` | `0x1abf5af008d59a95` | `0x67747ba58e2772c4` | No | `1` | `256` | `99.7%` | `97.0%` |
| `testvector12` | `5114880` | `0xea99cedfda5e141d` | `0xea99cedfda5e141d` | **Yes** | `0` | `0` | `99.6%` | `99.6%` |

*AVX2 `Q` scores matched Scalar `Q` scores identically to 0.1% on all 12 stereo vectors.*

#### Numerical Note (Scalar vs. AVX2+FMA C Reference)
- **8/24** outputs (`testvector02`, `03`, `04`, `12` × mono/stereo) are bit-identical (`0` differing samples).
- **16/24** outputs differ by at most `±1 LSB` (`Max |Δs16| == 1`) across `1` to `256` samples out of `1.0M–3.0M` total samples (`< 0.009%`) due to single-rounding explicit `vfmadd*` in AVX2 intrinsics (`celt_pitch_xcorr_avx2`, `silk_inner_product_FLP_avx2`) and SIMD float reductions.
- `opus-rs --features force-scalar` tracks deterministic parity against the **Scalar C Reference** table; Option R1 AVX2+FMA SIMD tracks Lean 4/Gappa proven error bounds, bit-exact `final_range`, `opus_compare Q >= 0.0%` (~97.4% mono / ~99.7% stereo), and deterministic own-profile FNV-1a regression checks.

### 4.3 Fast Standalone Verification Command (`< 5s`)
Reproduces all 24 Scalar C Reference Golden FNV-1a digests in `< 5 seconds` inside an auto-cleaned ephemeral temp directory (swap `build-scalar` for `build-avx2` to verify the AVX2+FMA table):

```bash
bash -euo pipefail -c '
D="$(mktemp -d -- "${TMPDIR:-/tmp}/opus_fnv_verify.XXXXXX")"; chmod 700 "$D"; trap "rm -rf \"\$D\"" EXIT
python3 - "$D" <<'\''PY'\''
import os, subprocess, sys
d = sys.argv[1]
c_src, c_bin = os.path.join(d, "h.c"), os.path.join(d, "h")
open(c_src, "w").write("#include <stdio.h>\n#include <stdint.h>\nint main(int c,char**v){FILE*f=fopen(v[1],\"rb\");uint64_t h=0xcbf29ce484222325ULL,n=0;unsigned char b[65536];size_t r;while((r=fread(b,1,sizeof b,f))>0){n+=r;for(size_t i=0;i<r;i++){h^=b[i];h*=0x100000001b3ULL;}}fclose(f);printf(\"%llu 0x%016llx\\n\",(unsigned long long)n,(unsigned long long)h);return 0;}\n")
subprocess.run(["gcc", "-O2", c_src, "-o", c_bin], check=True)
for ch in (1, 2):
  for i in range(1, 13):
    vid = f"{i:02d}"; out = os.path.join(d, f"v{vid}_{ch}.pcm")
    subprocess.run(["/opt/opus-ref/build-scalar/opus_demo", "-d", "48000", str(ch), "-ignore_extensions", f"/opt/opus-testvectors/opus_newvectors/testvector{vid}.bit", out], check=True, stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    n, h = subprocess.check_output([c_bin, out], text=True).strip().split()
    print(f"ch={ch} testvector{vid} bytes={n} fnv1a64={h}")
    os.remove(out)
PY'
```

### 4.4 Full RFC 8251 Conformance Matrix (M1c & M7 Gate)
- **Matrix**: `12` official vectors (`testvector01..12.bit`) × `5` sampling rates (`8000`, `12000`, `16000`, `24000`, `48000` Hz) × `2` channel counts (`mono`, `stereo`) = **`120` runs**.
- **Pass Criteria**:
  1. `opus_compare Q >= 0.0%` against `.dec` or `m.dec` on all `120/120` runs.
  2. `100%` bit-exact per-frame `final_range` match on every non-lost frame where `enc_final_range != 0`.
- **Harness Hygiene**: Always run `tests/run_vectors.sh` via `env --chdir="$TMPDIR"` in an ephemeral temp directory and assert stdout contains `All tests have passed successfully`.

---

## 5. Paired AVX2+FMA Benchmark Protocol

### 5.1 Matched Compilation Profiles
- **C Reference Baseline**: `/opt/opus-ref/build-avx2/libopus.a` (`gcc 13.3.0`, `-O3 -DNDEBUG -march=native -ffp-contract=off -fno-fast-math -mfpmath=sse`, AVX2+FMA enabled, zero `-ffast-math`).
- **Rust Target**: `cargo build --release` with `RUSTFLAGS="-C target-cpu=native"` (or `-C target-feature=+avx2,+fma,+bmi2`) matching the exact host ISA.

### 5.2 Anti-Distortion Rules
- **ZERO `std::hint::black_box` inside hot inner loops** (permitted only at the outer call boundary on input/output slice pointers to prevent dead-code elimination without distorting register allocation or SIMD vectorization).
- Disassembly (`objdump -d`) verifies that neither C nor Rust benchmarked loops suffer `.constprop` constant-folding bypasses or spurious `panic_bounds_check` calls.

### 5.3 Workloads, Timing & Performance Target
- **Micro-kernels**: CELT MDCT/IMDCT (`N = 120, 240, 480, 960`), KissFFT, `celt_pitch_xcorr`, SILK LPC/`inner_product`, Range Coder decode.
- **End-to-end**: Full 48 kHz stereo encode and decode across RFC 8251 test vectors.
- **Methodology**: Warmup ≥ 100 iterations (or ≥ 200 ms); measured ≥ 1,000 iterations (or ≥ 5 timed runs for full-stream workloads); report **median**, **IQR**, and **geometric mean** throughput ratio (`C_time / Rust_time` or `Rust_fps / C_fps`).
- **Option R1 Target**: **`0.98× – 1.28×`** parity against AVX2+FMA C reference across verified kernels (`≥ 0.98×` = no regression beyond 2% measurement noise).

---

## 6. 2-Tier CI Gate Contracts & Anti-Cheat Audit

### 6.1 Tier-1 PR Gate (`scripts/ci_tier1.sh` — Target `< 15s` Verification Core, `~2.7 GB` Image)
1. **Verus Compilation & Verification**: `verus --compile -C opt-level=3 -C target-feature=+avx2,+fma,+bmi2` on all Q1/Q2/Q3 Verus proof targets (`0 errors`).
2. **Standalone Gappa**: `gappa` on all `proofs/gappa/*.g` files (`< 0.5s`, `0 errors`).
3. **Disassembly Gate (`objdump -d`)**: `0 panic_bounds_check` in verified hot loops, exact expected `vfmadd*`/`vfmsub*`/`vfnmadd*` instruction counts, `0` x87 FP instructions, `0` `.constprop` on benchmarked kernels.
4. **Numerical & Golden Regression**: Runtime `MXCSR == 0x00001f80`, explicit-FMA witness test, zero fast-math audit, and Golden FNV-1a regression check.
5. **Anti-Cheat Audit (`scripts/audit_option_r1.sh`)**:
   - `0` `admit` / `assume` in `rust/src/`, `crates/`, and `proofs/verus/`.
   - `unsafe` and `#[allow(unsafe_code)]` strictly confined to `{rust/src/simd_i32.rs, rust/src/simd_f32.rs, rust/src/ffi.rs}`.
   - `#[verifier::external_body]` strictly confined to the 8 `Vec8I32` primitives, 9–10 `Vec8F32` primitives, and audited thin FFI/CPUID shims.
6. **Clean-Environment Note**: Under `env -i`, preserve `RUSTUP_HOME=/opt/rustup`, `CARGO_HOME=/opt/cargo`, and `PATH=/opt/cargo/bin:/usr/local/bin:/usr/bin:/bin`.

### 6.2 Tier-2 Nightly / DSP-Change Gate (`scripts/ci_tier2.sh`)
1. **Lean 4 Build**: `env --chdir=proofs/lean lake build` (bare `lake build`, narrow selective imports only, zero `import FloatLib` umbrella).
2. **Axiom Audit (`#print axioms`)**: Every exported Lean theorem depends strictly on subsets of `[propext, Classical.choice, Quot.sound]` (`0` `sorryAx`, `0` `Lean.ofReduceBool`, `0` `Lean.trustCompiler`).
3. **Hex Constant Table Sync**: Automated verifier confirming bit-for-bit equality between `f32::from_bits(0x...)` tables in `rust/src/celt/` and `FloatLib` `toBits32` definitions in `proofs/lean/`.

---

## 7. Rejected Tools (NO-GO Registry)

Locked per `ORIGINAL_REQUEST.md` §5 and M1a empirical verification:

| Tool / Pattern | Status | Reason |
|---|---|---|
| **Frama-C 33.0 WP + Why3 1.8.2 + Gappa** | **NO-GO** | Rejected in clean-room audit (Option R1 proposal §5). |
| **VCFloat2 (`coq-vcfloat`)** | **NO-GO** | Lacks 3-argument IEEE 754 FMA modeling. |
| **FPTaylor** | **NO-GO** | Build failures and stalled upstream maintenance. |
| **FloatSpec** | **NO-GO** | Superseded by `lean-dojo/FloatLib v4.3.0`. |
| **Full `import FloatLib` umbrella / `lake build FloatLib`** | **NO-GO** | Pulls 1,694 files; must use narrow selective imports only. |
| **Lean `native_decide`** | **NO-GO** | Introduces untrusted compiler axioms (`Lean.ofReduceBool`, `Lean.trustCompiler`); use `decide +kernel` only. |
