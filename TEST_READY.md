# TEST_READY.md — Opaque-Box E2E Testing Track Ready Signal (`opus-rs`)

**Status**: **READY** (Passed full 5-agent Verification Gate — 2× `APPROVE`, 2× `CONFIRMED`, Forensic Auditor `CLEAN`)  
**Published**: `2026-12-04T19:01:00Z`  
**Authoritative Spec**: `/home/antigravity/nusu-github/opus-rs/.agents/teamwork/ORIGINAL_REQUEST.md`  
**Project Architecture**: `/home/antigravity/nusu-github/opus-rs/PROJECT.md`  
**E2E Design Document**: `/home/antigravity/nusu-github/opus-rs/TEST_INFRA.md`  
**Suite Directory**: `/home/antigravity/nusu-github/opus-rs/e2e/` (25 Python 3.12 stdlib-only modules; zero external pip deps; zero committed binary blobs)

---

## 1. Exact Per-Tier Execution Commands (For Final Milestone M7 Phase 1)

Run from `/home/antigravity/nusu-github/opus-rs`:

```bash
# 0. Verify E2E suite self-tests (zero compiled Rust artifacts required):
python3 e2e/run_e2e.py --self-test -v

# 1. List all 383 registered tests & F01–F28 coverage matrix:
python3 e2e/run_e2e.py --list

# 2. Sequential Per-Tier E2E Execution (M7 Phase 1 Gate):
python3 e2e/run_e2e.py --tier 1
python3 e2e/run_e2e.py --tier 2
python3 e2e/run_e2e.py --tier 3
python3 e2e/run_e2e.py --tier 4

# 3. Full Suite with JSON & JUnit XML Artifacts:
python3 e2e/run_e2e.py --tier all --json-report /tmp/opus_e2e_report.json --junit-xml /tmp/opus_e2e.xml
```

### Optional Path Overrides & Filters
- `--rust-bin-dir <path>` (default: `target/release`)
- `--c-ref-dir <path>` (default: `tools/reference/bin`)
- `--vectors-dir <path>` (default: `tools/reference/opus_newvectors`)
- `--feature F01` or `--feature F22-F26` (repeatable)
- `--test <regex>`, `--exclude <regex>`, `--jobs N`, `--timeout SEC`, `--fail-fast`, `--keep-tmp`, `--skip-tier2-lean`

### Exit Codes
- `0`: All selected tests PASSED (`0` FAIL, `0` ERROR).
- `1`: One or more tests FAILED or ERRORed (missing binaries/libraries/scripts/vectors always hard-FAIL; zero silent skips).
- `2`: Invalid CLI arguments (including non-finite `--timeout nan/inf`), missing suite, or empty filter match.

---

## 2. Verified Coverage Summary (`383` Unique Tests Across Tiers 1–4)

| Tier | Category | Minimum Floor | Verified Count | Status |
|---|---|---|---:|---|
| **Tier 1** | Isolated Feature Coverage (`F01`–`F28`) | `>= 5` / feature (`>= 140`) | **162** (min `5`, max `10` / feature; `0` multi-feature inflation) | PASS |
| **Tier 2** | Boundary, Negative & Adversarial (`F01`–`F28`) | `>= 5` / feature (`>= 140`) | **169** (min `5`, max `10` / feature; `0` multi-feature inflation) | PASS |
| **Tier 3** | Cross-Feature Pairwise Combinations | Pairwise (`>= 28`) | **34** (`T3-01`..`T3-34`) | PASS |
| **Tier 4** | Real-World End-to-End Scenarios | `>= 14` scenarios | **18** (`T4-01`..`T4-18`) | PASS |
| **Total** | **Opaque-Box E2E Suite** | `>= 322` | **383** (`0` duplicates) + **5-group `--self-test`** | **PASS** |

---

## 3. Complete Feature Checklist (`F01`–`F28` — 28/28 Covered)

| Feature | Description | Suite File | T1 | T2 | T3 Refs | T4 Refs | Ready |
|---|---|---|---:|---:|---|---|---|
| **F01** | Option R1 Toolchain & Oracles (Verus/Z3, Gappa, Lean 4, C ref, RFC 8251 vectors) | `e2e/suites/test_f01_f05_core.py` | 5 | 5 | `T3-17..20` | `T4-01,08,14,15,16` | `[x]` |
| **F02** | PR #1 Base & Workspace Setup (`no_std`, `#![deny(unsafe_code)]`, licenses) | `e2e/suites/test_f01_f05_core.py` | 5 | 5 | `T3-33` | `T4-14` | `[x]` |
| **F03** | Upstream `503d81b1..de57d49` Core Delta (PLC, DTX, HOA 1–12, GH-491, `a136e7f`) | `e2e/suites/test_f01_f05_core.py` | 5 | 5 | `T3-08` | `T4-01,04,05,09,13` | `[x]` |
| **F04** | Upstream `503d81b1..de57d49` QEXT/PFA Delta (96 kHz, 24-bit, Ext 124, Custom/PFA) | `e2e/suites/test_f01_f05_core.py` | 5 | 5 | `T3-24` | `T4-07` | `[x]` |
| **F05** | Upstream `503d81b1..de57d49` DNN/WASM Delta (DRED, Deep PLC, OSCE, WASM) | `e2e/suites/test_f01_f05_core.py` | 5 | 5 | `T3-25` | `T4-05,18` | `[x]` |
| **F06** | Packet TOC, Framing & Padding (Q1 Verus, CVE-2013-0899) | `e2e/suites/test_f06_f10_q1_q2.py` | 5 | 5 | `T3-21,27` | `T4-01,12,13,14` | `[x]` |
| **F07** | Repacketizer & Extensions (Q1 Verus, IDs 0..127, pad/unpad) | `e2e/suites/test_f06_f10_q1_q2.py` | 5 | 5 | `T3-21,24,25` | `T4-01,07,12,14,18` | `[x]` |
| **F08** | Range Coder & Laplace (Q1 Verus, 10-config `final_range` invariance) | `e2e/suites/test_f06_f10_q1_q2.py` | 5 | 5 | `T3-26,27` | `T4-01,09,13,14` | `[x]` |
| **F09** | CELT CWRS/PVQ & Allocation (Q1 Verus, RFC 8251 mono/hybrid folding) | `e2e/suites/test_f06_f10_q1_q2.py` | 5 | 5 | `T3-26` | `T4-01,14` | `[x]` |
| **F10** | SILK Fixed-Point & Layout Invariants (Q1/Q2, LPC/NLSF, FEC, MS Families 0/1/2/255) | `e2e/suites/test_f06_f10_q1_q2.py` | 5 | 5 | `T3-26` | `T4-01,14` | `[x]` |
| **F11** | `Vec8I32` SIMD TCB & Integer Kernels (Q2 Verus, AVX2 vs `force-scalar` bit-exact) | `e2e/suites/test_f11_f16_simd_fp.py` | 5 | 5 | `T3-23,31,33` | `T4-14,16` | `[x]` |
| **F12** | `Vec8F32` SIMD TCB & FP Kernels (Q3 Verus, explicit FMA, subnormals, NaN/Inf) | `e2e/suites/test_f11_f16_simd_fp.py` | 5 | 5 | `T3-23,31,33` | `T4-14,16` | `[x]` |
| **F13** | Hex Constant Tables (`f32::from_bits`, Rust↔Lean bit-identity, 1-LSB mutation) | `e2e/suites/test_f11_f16_simd_fp.py` | 5 | 5 | `T3-32` | `T4-15` | `[x]` |
| **F14** | Standalone Gappa `1.4.1` Half-ULP Proofs (5 DSP kernels, IEEE-32 RNE, non-zero bounds) | `e2e/suites/test_f11_f16_simd_fp.py` | 5 | 5 | `T3-32` | `T4-14` | `[x]` |
| **F15** | Lean 4 + Mathlib + FloatLib `v4.3.0` Proofs (`lake build`, 3 axioms only, 0 `sorry`) | `e2e/suites/test_f11_f16_simd_fp.py` | 5 | 5 | `T3-32` | `T4-15` | `[x]` |
| **F16** | Numerical & Disassembly Contracts (`MXCSR=0x1f80`, explicit FMA, `objdump -d`, 0 x87) | `e2e/suites/test_f11_f16_simd_fp.py` | 5 | 5 | `T3-23,31` | `T4-14,16` | `[x]` |
| **F17** | Thin `extern "C"` ABI Layer (Q4, `cdylib`+`staticlib`, `gcc`+`clang`, CTL `4045`, NULL/OOB) | `e2e/suites/test_f17_c_abi.py` | 5 | 5 | `T3-20..22,33` | `T4-08,12,18` | `[x]` |
| **F18** | `ogg-core` (RFC 3533 CRC32 `0x04c11db7`, lacing `0/255/510`, multi-page, sync/holes) | `e2e/suites/test_f18_f21_container.py` | 6 | 8 | `T3-11,27` | `T4-02,11,12` | `[x]` |
| **F19** | `ogg-opus` Headers & Tags (RFC 7845/8486 Families `0/1/2/3/255`, v2..15, ch `255`, UTF-8, R128, Picture) | `e2e/suites/test_f18_f21_container.py` | 8 | 10 | `T3-05,08..10,22,28,29` | `T4-02..04,10,12` | `[x]` |
| **F20** | `ogg-opus` Muxer, Demuxer & Seeking (granule/pre-skip/end-trim, 80 ms pre-roll seek, chaining) | `e2e/suites/test_f18_f21_container.py` | 7 | 8 | `T3-11,12,22,28..30` | `T4-02,11` | `[x]` |
| **F21** | `opus-rtp` (RFC 7587/3550 `P=1`/`X=1`/`CC`, pure-Rust `.pcap` 3 DLTs + IPv4/6, UDP) | `e2e/suites/test_f18_f21_container.py` | 7 | 8 | `T3-14` | `T4-05,12` | `[x]` |
| **F22** | `opus-dsp-util` (resampler, `wav_permute_matrix`, downmix, 4th-order dither, WAV/AIFF/FLAC) | `e2e/suites/test_f22_f24_dsp_enc_dec.py` | 8 | 7 | `T3-04..07,16` | `T4-02..04,06,07,09,10,17` | `[x]` |
| **F23** | `opusenc` CLI (`xiph/opus-tools@41105874` parity, rate control, auto-downmix, privacy filter, CTLs) | `e2e/suites/test_f22_f24_dsp_enc_dec.py` | 10 | 9 | `T3-01..10,13,15..18,24,34` | `T4-02..07,09,10,13` | `[x]` |
| **F24** | `opusdec` CLI (`xiph/opus-tools@41105874` parity, rate/gain/float/dither/loss/chaining/range) | `e2e/suites/test_f22_f24_dsp_enc_dec.py` | 8 | 8 | `T3-01..13,15..18,24,28..30,34` | `T4-02..07,09..13,17` | `[x]` |
| **F25** | `opusinfo` CLI (`xiph/opus-tools@41105874` parity, `-q/-qq` exit 1, Family 3 matrix, validation) | `e2e/suites/test_f25_f26_info_rtp.py` | 7 | 9 | `T3-01..11,13,14,34` | `T4-02..05,09..12` | `[x]` |
| **F26** | `opusrtp` CLI (`xiph/opus-tools@41105874` parity, UDP loopback transmit & `--extract` PCAP) | `e2e/suites/test_f25_f26_info_rtp.py` | 6 | 7 | `T3-13,14,19` | `T4-05,12` | `[x]` |
| **F27** | Option R1 2-Tier CI & Anti-Cheat Gates (`ci_tier1.sh`, `ci_tier2.sh`, `audit_option_r1.sh`, 5 mutations) | `e2e/suites/test_f27_f28_ci_vec.py` | 5 | 5 | `T3-31..33` | `T4-14,15` | `[x]` |
| **F28** | RFC 8251 120-Run Conformance Matrix, Paired AVX2+FMA Benchmarks & C Interop | `e2e/suites/test_f27_f28_ci_vec.py` | 5 | 5 | `T3-23` | `T4-01,16` | `[x]` |

---

## 4. Independent 5-Agent Verification Gate Evidence (Iteration 2 — UNANIMOUS PASS)

| Verifier | Verdict | Key Verified Evidence |
|---|---|---|
| **Forensic Anti-Cheat Auditor (`iter2_aud`)** | **`AUDIT_VERDICT: CLEAN`** | Zero forbidden writes; 0 empty/stub/tautological tests; 0 silent skips; 0 `#[path = ...]` white-box imports; 0 C `libopus` fallback; 36-file RFC 8251 verification in both `F28` and `T4-01`; `0 ERROR`s on empty repo & fake `exit 0` stubs; `cwd=tmp_dir` isolation verified. |
| **Primary Reviewer (`iter2_rev1`)** | **`VERDICT: APPROVE`** | `25/25` `py_compile` PASS; `--self-test -v` `5/5` PASS; `F01_T1_01` PASS on host Verus `0.2026.11.29` + `/opt/verus/z3 4.16.0`; `run_opus_compare(..., ref_is_mono=True)` & `run_opus_compare_rfc8251` empirically verified against real compiled `src/opus_compare.c`; `TEST_INFRA.md` 100% consistent. |
| **Secondary Reviewer (`iter2_rev2`)** | **`VERDICT: APPROVE`** | `86/86` embedded C99 drivers (`172` compilations across `gcc` & `clang` `-std=c99 -O2 -Wall -Wextra -Werror`) PASS; `48/48` embedded Rust probes pass `rustfmt --edition 2021`; `4,293/4,293` AST `inspect.signature` bindings PASS (`0` errors); `0` external non-stdlib imports. |
| **Fault-Injection Challenger (`iter2_chal1`)** | **`CHALLENGE_VERDICT: CONFIRMED`** | All 383 tests verified across empty repo, pure `exit 0` stubs, sneaky `exit 0` stubs, always `exit 1` stubs, garbage-output stubs, and compiled dummy C ABI stubs: **`0 ERROR`s across every single probe**, zero false product passes, zero stray files in `repo_root`, zero `/tmp/opus_e2e_*` debris. |
| **Generator & Runner Challenger (`iter2_chal2`)** | **`CHALLENGE_VERDICT: CONFIRMED`** | All 8 synthetic generators verified against bitwise RFC oracles and real C libraries (`libopus 1.4`, `libFLAC 1.4.3` w/ MD5, `libogg 1.3.5`, `libopusfile 0.12`, `libpcap 1.10.4`, `libpng 1.6.43`, `/usr/bin/opusenc`, `/usr/bin/opusinfo`); `--timeout nan/inf/<=0` exit `2`; odd-length `0xFFFFFFFF` WAV fixed. |
