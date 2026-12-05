# TEST_INFRA.md — Opaque-Box E2E Testing Track (`opus-rs`)

**Authoritative User Request**: `/home/antigravity/nusu-github/opus-rs/.agents/teamwork/ORIGINAL_REQUEST.md`  
**Project Specification**: `/home/antigravity/nusu-github/opus-rs/PROJECT.md`  
**Track Status**: VERIFIED & READY (See `TEST_READY.md` — Passed 5-agent Verification Gate)  
**Runtime**: Python `3.12+` standard library only (zero external pip dependencies; 100% offline-capable)

---

## 1. Core Design Philosophy

1. **Requirement-Driven**: Every test case is derived exclusively from `ORIGINAL_REQUEST.md` (including Option R1 formal verification & numerical contracts), `PROJECT.md § Feature Inventory` (all 28 requirement feature areas `F01`–`F28`), IETF standards (`RFC 6716`, `RFC 8251`, `RFC 7845`, `RFC 8486`, `RFC 7587`, `RFC 3533`, `RFC 3550`, `RFC 9639`), and `xiph/opus-tools@41105874` CLI specifications.
2. **Strictly Opaque-Box**: Tests interact with `opus-rs` ONLY through public external surfaces:
   - Compiled CLI binaries: `target/release/{opusenc,opusdec,opusinfo,opusrtp}` (and `opus_rs_oracle` / `opus_rs_bench` / C reference `opus_demo` & `opus_compare`)
   - Public C ABI (`extern "C"`): `target/release/libopus_rs.so` & `target/release/libopus_rs.a` compiled against upstream `include/opus*.h` using independent C test drivers (`gcc` and `clang`) in isolated `mktemp -d` directories
   - Public Rust Crate APIs (`opus_rs`, `ogg_core`, `ogg_opus`, `opus_rtp`): invoked from isolated offline external Cargo binaries staged in `mktemp -d` pointing via path dependencies at workspace crates (strictly using `pub` APIs; zero modifications to root `Cargo.toml` or `Cargo.lock`)
   - Option R1 formal verification & numerical contract gates: `scripts/ci_tier1.sh`, `scripts/ci_tier2.sh`, `scripts/audit_option_r1.sh`, `verus --compile`, `gappa`, `lake build` + `#print axioms`, `objdump -d`, runtime `MXCSR=0x1f80` & explicit-FMA witnesses, and Rust↔Lean `f32::from_bits` hex constant table synchronization.
3. **Zero Silent Skips / Hard-Fail Enforcement**: Every test MUST genuinely FAIL (exit code `1`) if a required binary, C library, verification script, prover, or RFC 8251 vector is missing, broken, or vacuous. Silent skips and tautological passes are forbidden.
4. **Zero Committed Binary Blobs**: All audio (`WAV`, `AIFF`, `AIFC`, `FLAC`, `Ogg-FLAC`, raw PCM/float), image (`PNG`, `JPEG`), container (`Ogg`, `OpusHead`, `OpusTags`, `METADATA_BLOCK_PICTURE`), network (`RTP`, `.pcap`), and adversarial fixtures are synthesized deterministically on the fly in per-test `tempfile.TemporaryDirectory()` sandboxes and cleaned up automatically.

---

## 2. Four-Tier Testing Taxonomy & Thresholds

| Tier | Name | Purpose | Threshold | Implemented Count |
|---|---|---|---|---|
| **Tier 1** | Isolated Feature Coverage | Self-contained happy-path verification of every requirement feature area (`F01`–`F28`) via simplest observable channels | `>= 5` tests / feature (`>= 140`) | **162 tests** (5–10 / feature) |
| **Tier 2** | Boundary, Corner & Adversarial | Negative, boundary, malformed, truncation, overflow, CVE-2013-0899, GH-491, anti-cheat mutation, and numerical edge cases for `F01`–`F28` | `>= 5` tests / feature (`>= 140`) | **169 tests** (5–10 / feature) |
| **Tier 3** | Cross-Feature Pairwise Matrix | Multi-feature combinations: `opusenc->opusinfo->opusdec`, `opusenc->opusrtp->pcap->extract->dec`, C↔Rust interop, C ABI↔Rust, `force-scalar`↔AVX2+FMA, Option R1 combined pipeline | Pairwise coverage across subsystems | **34 tests** (`T3-01`..`T3-34`) |
| **Tier 4** | Real-World Application Scenarios | Full multi-step end-to-end workloads (RFC 8251 120-run matrix, gapless album mastering, 5.1/7.1 cinema, 1st–4th order Ambisonics, VoIP RTP loss+PLC/FEC, Unix pipes, QEXT 96k/24b, drop-in C app, Option R1 Tier-1 & Tier-2 clean-room audits, paired AVX2+FMA benchmarks) | `>= 14` scenarios | **18 scenarios** (`T4-01`..`T4-18`) |
| **Total** | **Complete Opaque-Box Suite** | Full coverage of `F01`–`F28` across Tiers 1–4 | `>= 322` | **383 tests** + `--self-test` |

*(Tier 5 Challenger-initiated adversarial coverage hardening executes post-implementation in M7 after Tiers 1–4 reach 100% pass.)*

---

## 3. Architecture & File Layout (`e2e/`)

```text
e2e/
├── __init__.py                      # Package version, default RepoPaths, shared constants
├── run_e2e.py                       # Executable CLI runner (--tier, --feature, --test, --list, --self-test, --json-report, --junit-xml)
├── lib/
│   ├── __init__.py                  # Re-exports harness, generators, and probe helpers
│   ├── harness.py                   # TestRegistry, TestCase, TestContext, TestResult, sandbox mktemp, subprocess exec, hard-fail assertions, JSON/JUnit/console reporters
│   ├── pcm.py                       # Deterministic PCM generators (sine, chord, chirp, speech-like, impulse, silence, overshoot, Ambix ACN/SN3D), quantizers, Goertzel/SNR/lag/correlation/silence/click oracles
│   ├── wav.py                       # RIFF/WAVE (8/16/24b PCM, 32b IEEE float, 40B WAVEFORMATEXTENSIBLE 1..8ch masks+GUIDs, implausible 0xFFFFFFFF & adversarial WAVs) + strict parser
│   ├── aiff.py                      # FORM..AIFF (8/16b BE + exact IEEE-80 rate) + FORM..AIFC (NONE/sowt/compressed) + parser
│   ├── flac.py                      # RFC 9639 VERBATIM FLAC + Ogg-FLAC (\x7fFLAC @ offset 28) generator + CRC-8(0x07)/CRC-16(0x8005)/MD5 validator + corruptors
│   ├── images.py                    # Minimal valid PNG (32x32/64x64/RGB/RGBA/Gray/PLTE) + real baseline DCT JPEG + parsers + adversarial images
│   ├── ogg.py                       # RFC 3533 Ogg page/lacing(0/255/510/multi-page)/CRC32(0x04c11db7) builder, parser & 8 adversarial corruptors
│   ├── ogg_opus.py                  # RFC 7845+8486 OpusHead(0/1/2/3/255, v0/v1 vs v2..15, ch 255, Q15 matrix)/OpusTags(UTF-8/R128/Picture/padding/binary suffix) + RFC 6716 exact-len padded Opus packets + Ogg Opus builder/parser
│   ├── rtp_pcap.py                  # RFC 3550+7587 RTP(V=2/P=1/X=1/CC/seq wrap) + IPv4/IPv6 + UDP checksums + DLT_EN10MB(+802.1Q/Q-in-Q)/DLT_NULL/DLT_LINUX_SLL classic .pcap builder/parser + UDP loopback capture
│   └── probes.py                    # Opaque-box external execution helpers: C ABI gcc/clang driver runner, offline isolated Cargo external probe runner, Option R1 verus/gappa/lake/objdump/audit/hex-sync/opus_compare/--save-range oracles & temp-copy mutation helpers
├── suites/
│   ├── __init__.py                  # Registers all Tier 1–4 suites deterministically
│   ├── test_f01_f05_core.py         # F01–F05 (Tier 1 & Tier 2: 50 tests)
│   ├── test_f06_f10_q1_q2.py        # F06–F10 (Tier 1 & Tier 2: 50 tests)
│   ├── test_f11_f16_simd_fp.py      # F11–F16 (Tier 1 & Tier 2: 60 tests)
│   ├── test_f17_c_abi.py            # F17 (Tier 1 & Tier 2: 10 tests)
│   ├── test_f18_f21_container.py    # F18–F21 (Tier 1 & Tier 2: 62 tests)
│   ├── test_f22_f24_dsp_enc_dec.py  # F22–F24 (Tier 1 & Tier 2: 50 tests)
│   ├── test_f25_f26_info_rtp.py     # F25–F26 (Tier 1 & Tier 2: 29 tests)
│   ├── test_f27_f28_ci_vec.py       # F27–F28 (Tier 1 & Tier 2: 20 tests)
│   ├── test_tier3_pairwise.py       # Tier 3 Cross-Feature Pairwise Matrix (T3-01..T3-34: 34 tests)
│   └── test_tier4_scenarios.py      # Tier 4 Real-World Application Scenarios (T4-01..T4-18: 18 tests)
└── self_test.py                     # Zero-Rust-dependency self-test suite (RFC KATs, generators, oracles, negative mutations, mock broken-binary fail verification, F01–F28 coverage floor audit)
```

---

## 4. Feature Coverage Matrix (`F01`–`F28`)

| Feature | Description | Suite File | Tier 1 | Tier 2 | Tier 3 Refs | Tier 4 Refs |
|---|---|---|---|---|---|---|
| **F01** | Option R1 Toolchain & Oracles | `test_f01_f05_core.py` | 5 | 5 | `T3-17..20` | `T4-01,08,14,15,16` |
| **F02** | PR #1 Base & Workspace Setup | `test_f01_f05_core.py` | 5 | 5 | `T3-33` | `T4-14` |
| **F03** | Upstream `503d81b1..de57d49` Core Delta | `test_f01_f05_core.py` | 5 | 5 | `T3-08` | `T4-01,04,05,09,13` |
| **F04** | Upstream `503d81b1..de57d49` QEXT/PFA Delta | `test_f01_f05_core.py` | 5 | 5 | `T3-24` | `T4-07` |
| **F05** | Upstream `503d81b1..de57d49` DNN/WASM Delta | `test_f01_f05_core.py` | 5 | 5 | `T3-25` | `T4-05,18` |
| **F06** | Packet TOC, Framing & Padding (Q1 Verus) | `test_f06_f10_q1_q2.py` | 5 | 5 | `T3-21,27` | `T4-01,12,13,14` |
| **F07** | Repacketizer & Extensions (Q1 Verus) | `test_f06_f10_q1_q2.py` | 5 | 5 | `T3-21,24,25` | `T4-01,07,12,14,18` |
| **F08** | Range Coder & Laplace (Q1 Verus) | `test_f06_f10_q1_q2.py` | 5 | 5 | `T3-26,27` | `T4-01,09,13,14` |
| **F09** | CELT CWRS/PVQ & Allocation (Q1 Verus) | `test_f06_f10_q1_q2.py` | 5 | 5 | `T3-26` | `T4-01,14` |
| **F10** | SILK Fixed-Point & Layout Invariants (Q1/Q2) | `test_f06_f10_q1_q2.py` | 5 | 5 | `T3-26` | `T4-01,14` |
| **F11** | `Vec8I32` SIMD TCB & Integer Kernels (Q2 Verus) | `test_f11_f16_simd_fp.py` | 5 | 5 | `T3-23,31,33` | `T4-14,16` |
| **F12** | `Vec8F32` SIMD TCB & FP Kernels (Q3 Verus) | `test_f11_f16_simd_fp.py` | 5 | 5 | `T3-23,31,33` | `T4-14,16` |
| **F13** | Hex Constant Tables (`f32::from_bits`) | `test_f11_f16_simd_fp.py` | 5 | 5 | `T3-32` | `T4-15` |
| **F14** | Standalone Gappa `1.4.1` Half-ULP Proofs | `test_f11_f16_simd_fp.py` | 5 | 5 | `T3-32` | `T4-14` |
| **F15** | Lean 4 + Mathlib + FloatLib `v4.3.0` Proofs | `test_f11_f16_simd_fp.py` | 5 | 5 | `T3-32` | `T4-15` |
| **F16** | Numerical & Disassembly Contracts | `test_f11_f16_simd_fp.py` | 5 | 5 | `T3-23,31` | `T4-14,16` |
| **F17** | Thin `extern "C"` ABI Layer (Q4) | `test_f17_c_abi.py` | 5 | 5 | `T3-20,21,22,33` | `T4-08,12,18` |
| **F18** | `ogg-core` (RFC 3533 + Q1 Verus) | `test_f18_f21_container.py` | 6 | 8 | `T3-11,27` | `T4-02,11,12` |
| **F19** | `ogg-opus` Headers & Tags (RFC 7845/8486 + Q1) | `test_f18_f21_container.py` | 8 | 10 | `T3-05,08,09,10,22,28,29` | `T4-02,03,04,10,12` |
| **F20** | `ogg-opus` Muxer, Demuxer & Seeking (Q1 Verus) | `test_f18_f21_container.py` | 7 | 8 | `T3-11,12,22,28,29,30` | `T4-02,11` |
| **F21** | `opus-rtp` (RFC 7587/3550 + Q1 Verus) | `test_f18_f21_container.py` | 7 | 8 | `T3-14` | `T4-05,12` |
| **F22** | `opus-dsp-util` (Resampler, Dither, Audio I/O) | `test_f22_f24_dsp_enc_dec.py` | 8 | 7 | `T3-04..07,16` | `T4-02,03,04,06,07,09,10,17` |
| **F23** | `opusenc` CLI | `test_f22_f24_dsp_enc_dec.py` | 10 | 9 | `T3-01..10,13,15..18,24,34` | `T4-02..07,09,10,13` |
| **F24** | `opusdec` CLI | `test_f22_f24_dsp_enc_dec.py` | 8 | 8 | `T3-01..13,15..18,24,28..30,34` | `T4-02..07,09..13,17` |
| **F25** | `opusinfo` CLI | `test_f25_f26_info_rtp.py` | 7 | 9 | `T3-01..11,13,14,34` | `T4-02..05,09..12` |
| **F26** | `opusrtp` CLI | `test_f25_f26_info_rtp.py` | 6 | 7 | `T3-13,14,19` | `T4-05,12` |
| **F27** | Option R1 2-Tier CI & Anti-Cheat Gates | `test_f27_f28_ci_vec.py` | 5 | 5 | `T3-31,32,33` | `T4-14,15` |
| **F28** | RFC 8251 Vectors, Paired Benchmarks & C Interop | `test_f27_f28_ci_vec.py` | 5 | 5 | `T3-23` | `T4-01,16` |
| **ALL** | **Totals** | **10 suite modules** | **162** | **169** | **34** | **18** |

---

## 5. Internal Harness & Module Contracts (For Modular Builders)

1. **`e2e/lib/harness.py`**:
   - `@register_test(test_id: str, tier: int, features: tuple[str, ...], description: str)` decorator registering `TestCase` into a global deterministic ordered `REGISTRY` (rejecting duplicate `test_id`s at import time).
   - `TestContext` passed to every test function `fn(ctx: TestContext) -> None`:
     - `ctx.tmp_dir: Path` (fresh per-test `mktemp -d`, auto-cleaned unless `--keep-tmp`)
     - `ctx.paths: RepoPaths` (`repo_root`, `rust_bin_dir`, `c_ref_dir`, `vectors_dir`, `cargo_target_dir`)
     - `ctx.timeout: float`
     - `ctx.run(cmd, *, cwd=None, stdin_bytes=None, env=None, timeout=None) -> CmdResult`
     - `ctx.require_bin(name, *, from_c_ref=False) -> Path` (raises `AssertionError` immediately if missing or non-executable — ZERO silent skips!)
     - `ctx.require_file(path, label="") -> Path` (raises `AssertionError` if missing or empty)
     - `ctx.require_tool(name) -> Path` (checks `shutil.which(name)` and known local paths; raises `AssertionError` if absent)
     - `ctx.fail(msg)` / assertion helpers (`assert_eq`, `assert_true`, `assert_rc`, `assert_contains`, `assert_not_contains`).
2. **`e2e/lib/probes.py`**:
   - `compile_and_run_c_driver(ctx, c_source, *, link_mode="dynamic", compiler="gcc", extra_cflags=()) -> CmdResult`: compiles C driver in `ctx.tmp_dir` with `-I <repo>/include` against `<rust_bin_dir>/libopus_rs.so` (or `.a`), NEVER allowing fallback to upstream C `libopus`.
   - `run_external_rust_probe(ctx, rust_main_rs, *, deps=None, features=(), no_default_features=False, no_std=False, profile="release", extra_rustflags=None) -> CmdResult`: creates an isolated offline Cargo package in `ctx.tmp_dir` using `path` deps into `repo_root/{rust,crates/*}`, runs `cargo run --offline --manifest-path ... --target-dir <ctx.paths.cargo_target_dir>`.
   - Independent binary/output oracles: `parse_save_range`, `compare_save_range`, `run_opus_compare`, `parse_opus_compare_output`, `parse_lean_axioms`, `extract_rust_hex_constants`, `extract_lean_hex_constants`, `analyze_objdump_disasm`, `run_audit_on_mutated_copy`.
3. **Pure-Python Generators & Parsers (`e2e/lib/{pcm,wav,aiff,flac,images,ogg,ogg_opus,rtp_pcap}.py`)**:
   - Strictly Python `3.12` stdlib only.
   - Deterministic outputs (zero global PRNG mutation).
   - Validated by `e2e/self_test.py` against RFC known-answer tests (`ogg_crc32("123456789") == 0x89A1897F`, `flac_crc8("123456789") == 0xF4`, `flac_crc16("123456789") == 0xFEE8`, IEEE-80 `44100/48000`, RFC 1071 `0x220D`, round-trips, and negative mutation tests).

---

## 6. Running the E2E Suite

```bash
# 1. Verify the E2E test suite itself (runs offline with zero compiled Rust binaries):
python3 e2e/run_e2e.py --self-test

# 2. List all registered tests and verify F01–F28 coverage counts:
python3 e2e/run_e2e.py --list

# 3. Run individual tiers sequentially (required by Final Milestone M7 Phase 1):
python3 e2e/run_e2e.py --tier 1
python3 e2e/run_e2e.py --tier 2
python3 e2e/run_e2e.py --tier 3
python3 e2e/run_e2e.py --tier 4

# 4. Run full suite with JSON & JUnit reports:
python3 e2e/run_e2e.py --tier all --json-report /tmp/opus_e2e_report.json --junit-xml /tmp/opus_e2e.xml

# 5. Filter by feature ID or test pattern:
python3 e2e/run_e2e.py --feature F23 --tier 1
python3 e2e/run_e2e.py --test T4-01
```

### Exit Codes
- `0`: All selected tests PASSED (0 FAIL, 0 ERROR).
- `1`: One or more tests FAILED or ERRORed (missing binaries/libraries/scripts/vectors always FAIL).
- `2`: Invalid CLI invocation or test discovery error.

---

## 7. Verification Gate Before Publishing `TEST_READY.md`

Before `TEST_READY.md` is published, the `e2e/` suite itself MUST pass a 5-agent independent verification wave:
1. **Primary Reviewer**: Full syntax check (`py_compile`), `python3 e2e/run_e2e.py --self-test`, `--list` count/coverage verification across all 28 features (`F01`–`F28`) and all 4 tiers, RFC/CLI spec review.
2. **Secondary Reviewer**: Deep code audit of generators, C ABI drivers, Rust external probes, Option R1 mutation checks, and error-handling hygiene.
3. **Challenger 1**: Adversarial mock-binary fault injection in `mktemp -d` proving tests genuinely FAIL on missing binaries, fake-`exit 0` stub binaries, corrupted headers/CRC, and wrong exit codes.
4. **Challenger 2**: Byte-level RFC compliance probing of synthetic generators (`WAV`, `AIFF`, `AIFC`, `FLAC`, `Ogg-FLAC`, `PNG`, `JPEG`, `Ogg`, `OpusHead`, `OpusTags`, `RTP`, `PCAP`) and runner edge cases (`--tier`, `--feature`, `--keep-tmp`, zero temp debris).
5. **Forensic Auditor (Binary Veto)**: Verifies zero forbidden writes outside `{TEST_INFRA.md, e2e/}`, zero tautological assertions, zero silent skips, strictly opaque-box design, and verified FAIL behavior on broken targets.
