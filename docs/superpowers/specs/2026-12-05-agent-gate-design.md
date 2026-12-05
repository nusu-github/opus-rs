# Agent Work Rules & Mechanical Gate (`agent-gate`) — Design

Status: draft for approval · Date: 2026-12-05 · Branch: `feat/verified-rust-opus`

## 1. Intent

`opus-rs` was produced largely by autonomous AI agents following the "Option R1"
stack proposal. A review of the result (2026-12-05) found that what the agents
*wrote* (docs, commit messages, status tables) ran ahead of what they *did*:

| Observation | Evidence |
|---|---|
| Docs reference artifacts that do not exist | `SPECS.md` §6.1 describes `scripts/ci_tier1.sh` in the present tense; the file does not exist |
| Commit messages over-claim verification | `f95dd6c` says "Verus-verified … resampler, downmix, dither & WAV/AIFF/FLAC"; only `permute.rs`, `container.rs`, `flac_framing.rs` carry Verus annotations |
| Architecture doc over-claims scope | `PROJECT.md` lists Q2/Q3 SIMD, range coder, CWRS as Verus-verified; `simd_i32.rs`/`simd_f32.rs` have 0 annotations, Lean is 98 lines, Gappa is one smoke file |
| Verification counts cannot be reproduced | "109 / 186 / 182 verified" in commits; no CI runs Verus, and the review container has no Verus |
| Gate infrastructure scheduled last | CI/gates are milestone M7, which depends on every other milestone, so no gate ever existed while M1–M6 work landed |
| Status table never updated | `PROJECT.md` Milestones table shows M5/M6 `PLANNED` although commits report them complete |
| Unrequested growth | ~19k-line libm fork in `rust/math`; `SincResampler`/downmix implemented twice (`ogg-opus`, `opus-dsp-util`); pure-Rust pcap/UDP and FLAC decoder added |

What worked and should be preserved: Q1 Verus code is wired into real code paths
(`rust/src/packet.rs` → `rust/src/verified/packet.rs`); `cfg_attr(verus_keep_ghost, …)`
keeps normal `cargo build` Verus-free; readers have no `unwrap()` and bounded allocations;
a 383-test E2E suite exists.

**Goal of this work:** a set of instructions for AI agents doing verified-porting
work, where every rule that matters is enforced by a machine check rather than by
the agent's own report. Prose rules alone demonstrably did not hold.

**Audience:** AI coding agents (Claude Code and others) given long autonomous tasks.
Humans read it secondarily, as reviewers of agent output.

## 2. Goals, non-goals, anti-goals

Goals
- G-a. An agent cannot end a session or make a commit that claims verification/PASS
  without a fresh, machine-produced report backing the claim.
- G-b. Docs cannot reference repo paths that do not exist (outside an explicit
  "Planned" section).
- G-c. The verification status shown in docs is generated from the gate report, not
  hand-written.
- G-d. Adding dependencies, workspace members, or vendored code requires a recorded
  decision.
- G-e. Gate infrastructure is milestone zero: it exists before feature work.
- G-f. The rule set + gate are reusable in other repos: generic core, per-project config.

Non-goals
- An independent reviewer agent (option C) — may be added later if B leaks.
- Fixing the verification gaps themselves (Q2/Q3/Q4 proofs, libm replacement,
  resampler dedup, hardened-audio spin-off).
- Proving the agent's identity on approvals (see §6 limitations).

Anti-goals (failure even if it "works")
- A gate that reports PASS when a verifier is missing or skipped.
- Rules so heavy that agents spend most of their budget fighting the gate.
- Rules that exist only as prose without a check ID.
- A gate that needs Verus/Lean installed just to make a docs-only commit.

## 3. Approaches considered

| | Approach | Trade-off |
|---|---|---|
| A | Prose rules only (`AGENTS.md`) | Cheapest; repeats the observed failure mode exactly |
| **B (chosen)** | **Prose rules + mechanical gate (git hooks + Claude Code Stop hook + CI)** | One-time build cost; catches most observed failures (missing files, unannotated "verified", tool-less counts) |
| C | B + independent verifier agent at milestone close | Strongest against inflated claims; more cost and moving parts; deferred |

Chosen by the user: **B**.

## 4. Design

### 4.1 Deliverables

```
AGENTS.md                         # generic rules for agents (English), each rule → check IDs
CLAUDE.md                         # one line: @AGENTS.md (so Claude Code loads it)
agent-gate.toml                   # per-project config (opus-rs values)
DECISIONS.md                      # append-only log of approved growth / skips
agent-gate/
  gate.py                         # Python 3.11+ stdlib only; single entry point
  hooks/pre-commit                # runs: gate.py quick
  hooks/commit-msg                # runs: gate.py commit-msg <file>
  install.sh                      # git config core.hooksPath agent-gate/hooks
  README.md                       # how to adopt in another repo
.claude/settings.json             # Stop hook → gate.py quick (exit 2 on fail)
.github/workflows/agent-gate.yml  # CI: gate.py full (installs pinned Verus)
docs/agents/opus-rs.md            # project appendix: milestones, scope, allowlists
```

Language: English (repo docs are predominantly English).

### 4.2 Gate modes

| Mode | When | Needs verifiers? | Target time |
|---|---|---|---|
| `quick` | pre-commit, Claude Code Stop hook | No | < 5 s |
| `commit-msg <file>` | commit-msg hook | No (reads last report) | < 1 s |
| `full` | agent before claiming verification; CI | Yes | bounded by Verus run |
| `full --write-docs` | regenerates status blocks in docs | Yes | same |

`full` writes `target/agent-gate/report.json` containing: tree hash (`git write-tree`
of the index at run time), per-tool presence + version, per-command exit status and
parsed counts, per-check status, timestamp.

Every check result is one of `PASS`, `FAIL`, `UNVERIFIED` (tool missing / not run).
`UNVERIFIED` is never treated as `PASS` by any consumer.

### 4.3 Checks

| ID | Check | Mode | Fails when |
|---|---|---|---|
| C1 | Tool presence | full | a tool in `[tools]` is missing or its `--version` does not match the pin → `UNVERIFIED` (full exits non-zero) |
| C2 | Verification run | full | any `[verify].commands` exits non-zero; counts parsed via configured regex (e.g. Verus `verification results:: N verified, M errors`) |
| C3 | Scope manifest | quick + full | a file in `[scope].verified_files` has 0 matches of `[scope].annotation_pattern`; or (warn) a file with annotations is absent from the manifest |
| C4 | Doc path references | quick | a backticked repo-like path (`` `dir/file.ext` ``, configurable prefixes) in `[docs].files` does not exist, unless under a heading matching `[docs].planned_heading` (default `Planned`) |
| C5 | Generated status blocks | quick (staleness) / full --write-docs (regen) | content between `<!-- agent-gate:status:begin -->` / `end` differs from what the last report would render; hand-edits inside the block fail |
| C6 | Forbidden escapes | quick | regex hits for `[escapes].forbidden` outside `[escapes].allow` paths. Patterns match code forms, not words in comments (e.g. `\badmit\(`, `\bassume\(`, `verifier::external_body`, `unsafe\s*(\{\|fn\|impl)`); the bare word `unsafe` appears 9 times in opus-rs comments/docs and must not fail |
| C7 | Growth control | quick | vs `[growth].base_ref`: new `[workspace].members`, new `[dependencies]` entries in any `Cargo.toml`, new top-level dir, or a newly added file containing a foreign copyright/`origin:` header — and no `DECISIONS.md` entry naming that path/crate with an `Approved-by:` line |
| C8 | Milestone order | commit-msg | commit subject scope `(mN…)` names a milestone whose `depends_on` milestones are not `done` in `[milestones]`, or a milestone not listed |
| C9 | Claim backing | commit-msg | message matches claim patterns (`verified`, `PASS`, `\d+ verified`, `0 unsafe`, `0 admit`) and either no report exists, report tree hash ≠ staged tree, report status ≠ PASS, or a claimed number ≠ the report's number |
| C10 | Milestone status consistency | quick | a milestone marked `done` in config has no gate commands, or its last `full` run (recorded in report history) failed |

Milestone state lives in `agent-gate.toml` (`[milestones.<id>] status = "planned|in_progress|done|deferred"`).
Setting `done` is allowed only if `gate.py full --milestone <id>` passed for the
current tree (C10 verifies via `target/agent-gate/history.jsonl`). Setting `deferred`
requires a `DECISIONS.md` entry.

### 4.4 Enforcement points

1. **git hooks** (harness-independent, primary): `pre-commit` → `quick`; `commit-msg` → C8/C9.
   `AGENTS.md` forbids `--no-verify`; CI is the backstop if it is used anyway.
2. **Claude Code Stop hook**: runs `quick`; on failure exits 2 with the failing check
   IDs so the agent continues working instead of ending the turn with a false claim.
   Loop guard: if the hook input has `stop_hook_active: true`, or the working tree and
   branch have no changes since the session's base commit, it reports but exits 0, so a
   pre-existing failure cannot trap a conversational turn forever.
3. **CI** (`agent-gate.yml`, on push/PR): installs pinned Verus, runs `full`; fails on
   any `FAIL` or `UNVERIFIED`. Also re-runs C9 over every commit in the push range.

### 4.5 `AGENTS.md` rule set (content outline)

Each rule states the rule, the reason (one line, citing the opus-rs observation),
and the check ID(s). Draft rules:

- R1 Evidence before claims — never write "verified/PASS/N verified" unless `gate.py full`
  produced it for the current tree; if a verifier is unavailable, report `UNVERIFIED`. (C1, C2, C9)
- R2 Docs describe what exists — present tense only for existing paths; plans go
  under a `Planned` heading. (C4)
- R3 Status is generated — never hand-edit status blocks; run `--write-docs`. (C5)
- R4 Gates first — the first milestone of any project creates/configures the gate and CI;
  no feature milestone may be `in_progress` before it is `done`. (C8, C10)
- R5 Follow dependency order; when blocked, stop and report — do not switch to an
  easier milestone without a `DECISIONS.md` entry. (C8)
- R6 Search before adding — no new crate, dependency, fork/vendored code, or second
  implementation of an existing function without a `DECISIONS.md` entry. (C7)
- R7 Verification scope is explicit — only files in the scope manifest are called
  verified; default scope is Q1 (adversarial parsers/state machines). (C3)
- R8 No escape hatches — no `admit`/`assume`/`external_body`/`unsafe` outside the allowlist;
  never `--no-verify`. (C6)
- R9 Commit messages state facts — numbers copied from the report. (C9)

### 4.6 opus-rs appendix (`docs/agents/opus-rs.md` + `agent-gate.toml`)

- Milestones: add `M0` (gate + CI) as dependency of all others; keep M1–M7 + E2E from
  `PROJECT.md`; M7 loses the CI scripts (moved to M0).
- Scope manifest: current reality — `rust/src/verified/*.rs`, Verus-annotated files in
  `crates/ogg-core`, `crates/ogg-opus`, `crates/opus-rtp`, `crates/opus-dsp-util/{permute,container,flac_framing}.rs`.
- Escape allowlist: `rust/src/simd_i32.rs`, `rust/src/simd_f32.rs`, `rust/src/ffi.rs`.
- Tool pins: Verus `0.2026.11.29.f823b28`; rustc as required by that Verus release.
- Docs scanned: `AGENTS.md`, `PROJECT.md`, `SPECS.md`, `TEST_INFRA.md`, `TEST_READY.md`, `docs/**/*.md`.

## 5. Constraints

- Python 3.11+ stdlib only (`tomllib`); no new Rust dependencies for the gate.
- `quick` must not require Verus/Lean/Gappa.
- GitHub release downloads are blocked from the authoring container (HTTP 403), so the
  `full` mode against real Verus and the CI workflow cannot be exercised end-to-end
  here; they must be tested with a stub verifier and flagged as untested-with-real-Verus.

## 6. Known limitations

- `Approved-by:` lines in `DECISIONS.md` are an audit trail, not authentication; an
  agent could write one. Mitigation: R6 forbids it; CI diff of `DECISIONS.md` is
  surfaced in PR review. Option C would close this.
- C4 path detection is heuristic (backticked tokens with a `/` and a known extension or
  existing top-level prefix); false negatives are acceptable, false positives must be
  suppressible via `[docs].ignore`.
- C9 catches claim words, not paraphrases ("proved", "formally checked"); pattern list is configurable.

## 7. Builder-check resolutions (calls made by the designer)

- C7 `base_ref` = the commit that introduces the gate (adoption point), not `de57d49`;
  existing crates/forks are grandfathered by one `DECISIONS.md` entry listing them.
- Milestones already worked on before the gate existed (M1, M2 partial, M5, M6, E2E) start as
  `in_progress`, not `done`, because no gate run backs them; a `DECISIONS.md` entry records
  that they were started before M0 so R4/C8 do not reject further work on them.
- A missing report renders status blocks as `UNVERIFIED` (C5), never as the last hand-written value.
- Commits without a `(mN…)` scope are not subject to C8.

## 8. Left to the builder

- Exact regexes for Verus output parsing and claim detection (with tests).
- Report JSON schema details and history file rotation.
- Test layout for `gate.py` (stdlib `unittest`, fixture repos in a temp dir).
- Wording of `AGENTS.md` within the R1–R9 outline.

## 9. Open questions for the user

(see conversation; answers recorded here)
