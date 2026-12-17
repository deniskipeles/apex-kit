# AGENTS.md

Working notes for AI agents on **apex-kit** (private: `deniskipeles/apex-kit`), a Rust
workspace that cannot be compiled on this machine.

Read §1 and §2 before touching anything. Everything else is reference.

## Contents

1. [Hard rules](#1-hard-rules)
2. [Before you commit](#2-before-you-commit)
3. [The pipeline](#3-the-pipeline)
4. [Formatting Rust without rustfmt](#4-formatting-rust-without-rustfmt)
5. [The CI debug loop](#5-the-ci-debug-loop)
6. [Admin UI (local checks)](#6-admin-ui-local-checks)
7. [Python suite (CI only, debug binary)](#7-python-suite-ci-only-debug-binary)
8. [Known failing Rust tests](#8-known-failing-rust-tests)
9. [Why nothing is built locally](#9-why-nothing-is-built-locally)
10. [Workflow internals](#10-workflow-internals)
11. [Troubleshooting](#11-troubleshooting)
12. [Branch, commit, PR](#12-branch-commit-pr)
13. [Repository layout](#13-repository-layout)

## 1. Hard rules

1. **Never install Rust, Cargo or rustup here.** Their absence is deliberate: with no
   `cargo` on `PATH` nobody can run it by accident. Do not "just quickly" install it to
   format or check something.
2. **Never run `cargo` locally** — not `check`, `build`, `test`, `fmt`, `clippy`, `run`.
   This workspace OOMs the box (`signal: 9`) or fills the disk before it finishes.
3. **Never build release while debugging.** Release takes 30+ minutes and tells you nothing
   that `cargo check` or a debug build does not.
4. **All Rust compilation and every test that runs the binary happen on GitHub Actions.**
   Push, watch, read the log, fix. That is the whole loop.
5. **Python tests run against the *debug* binary, never release.**
6. **Never make the suite look green by adding `#[ignore]`, deleting assertions, or
   loosening them silently.** If you quarantine a test, say so explicitly in the commit and
   in your report.

Fine to do locally: read/edit code, `rg`/`grep`/`find`, `git`, `gh`, YAML/JSON validation,
and all `admin-ui/` work (§6).

## 2. Before you commit

Run this checklist every time. Steps 1 and 2 are the ones agents skip and regret.

| # | You changed | Do this | Gate that catches it |
| --- | --- | --- | --- |
| 1 | Any `.rs` file | Format via §4 **before** committing. Formatting is part of committing, not part of fixing a red build. | Pipeline stage 1 (`cargo fmt --check`) |
| 2 | Anything in `admin-ui/` | `npm run lint`, `npx tsc --noEmit`, `npm run build` (§6) | Nothing in CI — you are the gate |
| 3 | Tests | Read §8 first; new failures are yours | Pipeline stage 3 |
| 4 | `apexkit_tools/test/pysuite/` | Expect them to run in stage 5 only | `pysuite` job |
| 5 | Only docs/YAML | Nothing to run | — |

Then commit, push to an `openhands/**` or `dev/**` branch, and watch (§5). A change is not
verified until the run is green.

## 3. The pipeline

[`.github/workflows/openhands-dev.yml`](.github/workflows/openhands-dev.yml) runs on pushes
to `openhands/**` and `dev/**` (plus manual dispatch), on `ubuntu-latest` (4 vCPU / 16 GB).

| Job | Stage | Command | Status |
| --- | --- | --- | --- |
| `check` | 1 | `cargo fmt --all -- --check` | **hard gate** |
| `check` | 2 | `cargo check --workspace --all-targets` | **hard gate** |
| `check` | 3 | `cargo test --workspace --no-fail-fast` | **report-only** (see below) |
| `pysuite` | 4 | `cargo build -p apexkit-cli` (debug) | **hard gate** |
| `pysuite` | 5 | `pytest -q` (127 tests, `APEXKIT_BIN=target/debug/apexkit-cli`) | **hard gate** |

Stages 1–3 are sequential steps of one job: each fails the job, so a later stage never runs
on a broken earlier one. `pysuite` declares `needs: check`, so it only runs after the `check`
job passes.

**Why stage 3 is report-only:** 16 tests fail on `main` for pre-existing reasons (§8). A
hard-gating test stage would block `pysuite` and the whole debug loop, so `cargo test` runs
with `continue-on-error: true` and `--no-fail-fast` (one run lists every failure). The
failures are still printed, and the step is marked failed in the UI.

**To restore strict ordering** once §8 is empty: delete `continue-on-error: true` from the
Tests step, then split `cargo test` into its own `tests` job that `pysuite` needs. Until
then, diff your run's failing set against §8: anything new is yours.

## 4. Formatting Rust without rustfmt

`cargo fmt --check` is pipeline stage 1, so unformatted Rust fails the run before anything
compiles. Since rustfmt is not installed here (rule 1), you format *through CI* — with the
same rustfmt version the gate uses. Treat this as a normal pre-commit step, not an emergency.

### The procedure

```bash
# 1. Commit your work first: the runner formats the pushed ref, not your working tree.
git add -A && git commit -m "wip: <what changed>"
git push -u origin openhands/<topic>

# 2. Ask CI to format that exact ref
gh workflow run cargo-fmt-patch.yml --ref openhands/<topic>
RUN=$(gh run list --workflow=cargo-fmt-patch.yml --branch openhands/<topic> \
        --limit 1 --json databaseId --jq '.[0].databaseId')
gh run watch "$RUN" --exit-status

# 3. Apply the patch it produced
rm -rf /tmp/fmt && gh run download "$RUN" -n fmt-patch -D /tmp/fmt
git apply /tmp/fmt/fmt.patch

# 4. Commit the formatting (skip if the patch was empty — you were already clean)
git commit -am "style: cargo fmt" && git push
```

Notes:

- An **empty** `fmt.patch` means the branch was already formatted. Nothing to do.
- The tool has `contents: read` and never pushes. It only hands you a diff.
- Artifacts expire after 7 days; re-dispatch instead of hunting for an old one.
- A `git apply` conflict means the branch moved after dispatch: re-dispatch, re-apply.
  `git apply --3way` only if the branch is otherwise up to date.
- The branch must contain `cargo-fmt-patch.yml`, i.e. branch off current `main`.

### Write formatted code in the first place

Aim for a zero-byte patch so step 2 is a no-op:

- 4-space indent, trailing commas in multi-line calls, wrap at 100 columns.
- Long builder calls in tests are the usual offender. If a line exceeds 100 columns,
  rustfmt breaks every argument onto its own line — write it that way.
- Do not reformat files you did not touch, and never bundle a repo-wide reformat into a
  feature commit.

## 5. The CI debug loop

```bash
git checkout -b openhands/<short-topic>          # must match the trigger pattern
git add -A && git commit -m "<what changed>"
git push -u origin openhands/<short-topic>

gh run list --branch openhands/<short-topic> --limit 5
gh run watch <RUN_ID> --exit-status              # live, exits non-zero on failure

gh run view <RUN_ID> --log-failed                # only the failing step
gh run view <RUN_ID> --log-failed | tail -n 200

gh run rerun <RUN_ID> --failed                   # infra flake only
```

`gh` picks up `GITHUB_TOKEN`; if auth complains, `export GH_TOKEN="$GITHUB_TOKEN"` first.

**Etiquette**

- One cause per push. A cold compile is 10+ minutes; unrelated guesses waste it and blur the
  signal.
- Keep pushing to the same branch. No new branch or PR per attempt.
- If you already know the fix while a run is going, just push — `concurrency` cancels the
  superseded run.
- Never claim success without a green run. Reasoning is not verification.

## 6. Admin UI (local checks)

`admin-ui/` (`apex-kit/admin-ui/*`) is plain TypeScript/React, so verify it here — CI does
not lint it. Run this whenever you touch it, before pushing:

```bash
cd admin-ui
npm ci                 # once, or after package.json changes
npm run lint           # eslint --max-warnings 0: warnings are failures too
npx tsc --noEmit       # the `build` script is vite-only and does NOT typecheck
npm run build          # proves the bundle still builds
```

There is no unit-test runner (`npm test` does not exist). "Tested" means lint + typecheck +
build.

**Baseline on `main` (2026-12-17) — lint and typecheck are already red:**

| Check | Baseline | Notes |
| --- | --- | --- |
| `npm run build` | **passes** | The reliable gate, ~5 s |
| `npm run lint` | **fails**: 11 errors, 566 warnings | Mostly `no-case-declarations`; `--max-warnings 0` makes warnings fatal |
| `npx tsc --noEmit` | **fails**: 26 errors | Concentrated in `src/lib/apiClient.ts` |

So the bar is **no new problems**, not a clean run:

```bash
npm run lint > /tmp/lint.after 2>&1; npx tsc --noEmit > /tmp/tsc.after 2>&1
grep -cE '^\s+[0-9]+:[0-9]+\s+error' /tmp/lint.after   # must not exceed 11
grep -c 'error TS' /tmp/tsc.after                      # must not exceed 26
```

Fix what you introduce. Do not clear the backlog in an unrelated change, and never silence
rules with blanket `eslint-disable`. Nothing in CI catches a UI regression.

## 7. Python suite (CI only, debug binary)

`apexkit_tools/test/pysuite/` holds 127 pytest tests that drive a **prebuilt** binary: they
copy it to a temp dir, boot it on a free port, and hit the HTTP API. `conftest.py` never
builds anything — it takes `--bin`, `APEXKIT_BIN`, or a default path.

- Runs as the `pysuite` job after the `check` job passes: debug build, then `pytest -q`.
- Measured: the debug binary is **1.3 GB** (default debug info; ~900 MB only if debug info
  is stripped), the cold debug build is ~8 min, the tests take ~80 s.
- **Never run it locally**, and never point it at a release binary.
- To narrow a run while debugging, temporarily add `-k <expr>` or a test path to the
  `pytest` step (e.g. `pytest -q test_smoke.py`), then revert before merging.
- Failures print the pytest traceback plus the server's log tail, because `harness.py`
  surfaces it on boot failure.

## 8. Known failing Rust tests

`cargo test --workspace --no-fail-fast` on `main` (2026-12-17) reports **16 failures**. Four
more were already fixed as stale expectations: `admin_users_requires_admin` and
`create_collection_requires_auth` (403, not 401), `admin_logs_listing` (queried
`type=system` after writing an audit row), `graphql_status_query_works` (`_status` ->
`status`).

| Count | Tests | File | Observed |
| --- | --- | --- | --- |
| 7 | `index_and_search_returns_matching_record`, `upsert_replaces_previous_document`, `delete_record_removes_from_index`, `index_batch_indexes_all_records`, `instant_search_returns_scored_snippets`, `numeric_field_is_searchable`, `search_is_prefix_and_case_insensitive` | `apexkit-core/tests/search_test.rs` | Index returns 0 hits; the whole tantivy path fails, not one case |
| 4 | `cors_preflight_allows_configured_methods`, `compression_negotiation_works`, `rate_limit_headers_are_present`, `tenant_header_for_unknown_tenant_returns_not_found` | `apexkit-api/tests/middleware_test.rs` | 405 on preflight, 500 on compressed response, missing rate-limit headers, 500 instead of 404 for an unknown tenant |
| 2 | `metrics_endpoint_responds`, `openapi_spec_is_served` | `apexkit-api/tests/system_routes_test.rs` | 501 from `/metrics`, non-JSON body from the OpenAPI route |
| 2 | `test_policy_sql_compilation`, `test_log_directive_policies` | `apexkit-core/tests/policies.rs` | Compiled SQL shape drifted (`NOT (...)` handling) |
| 1 | `local_storage_list_prefix_finds_files` | `apexkit-core/tests/realtime_storage_test.rs` | `NotFound` on a path the test assumes exists |

The middleware and search failures look like real behaviour bugs, not stale assertions, so
they need product decisions rather than blind test edits. Diff your run against this list;
anything new is yours to fix. When the list is empty, make stage 3 a hard gate (§3).

## 9. Why nothing is built locally

The dependency graph pulls in `ort`/ONNX Runtime, `candle`, `wasmtime`, `tantivy`, `oxc`,
`rquickjs`, vendored OpenSSL (`native-tls-vendored`), bundled SQLite, and `protobuf-src`
(builds `protoc` from source via CMake). That needs several GB of RAM and disk per compile;
here it dies with `signal: 9 (SIGKILL)` or `No space left on device`. Runners have the
memory, and the workflow frees disk and caches the registry plus `target/` between runs.

## 10. Workflow internals

- **Cache:** `Swatinem/rust-cache@v2` with `save-if: true`, saved on every branch so the next
  push reuses the previous compile. Do not go back to `main`-only saving; that makes every
  debug push cold.
- **Never add `cache-on-failure: true`.** GitHub caches are immutable per key, so a run that
  dies early (missing system lib, syntax error) permanently claims the key with a partial
  `target/` and every later run recompiles the rest. Only green runs may seed a cache.
- **Poisoned cache** (warm runs still take ~13 min): `gh cache delete --all`, then push and
  let one green run finish.
- **Budget:** each job keeps its own cache (`...-check-...` 1.19 GiB, `...-pysuite-...`
  1.76 GiB) against a 10 GiB repo limit. If it fills: `gh cache list`, `gh cache delete <id>`.
- **Env:** `CARGO_INCREMENTAL=0` keeps `target/` small (incremental only helps repeated
  local compiles, which never happen). `CARGO_TERM_COLOR=never` keeps logs greppable.
- **Features:** default only. Do not add `--all-features` (pulls `cuda`, no runner has it) or
  `--release`.
- **Timings** (warm): `check` ~10 min (mostly `cargo test` linking test binaries), `pysuite`
  ~6.5 min (~80 s of it pytest). Cold, before the test stage existed: `check` 10m35s,
  `pysuite` 12m58s. Timeouts: 90 min (`check`), 120 min (`pysuite`).
- **Concurrency:** both jobs share one group, so a new push cancels the previous run.
- **System packages:** `cmake` + `perl` (protobuf-src, vendored OpenSSL), `nasm` (`rav1e`
  from `image`'s avif encoder panics without it), `pkg-config`, `libssl-dev`. If a new
  dependency adds a C/asm build script, install the tool instead of disabling the feature.
- **Verified runs:** `50076873303` cold 13m14s, `50079918485` warm 3m54s, `50116598865`
  (first `pysuite`, 127 passed), `50132217109` (full pipeline green while reporting the 16
  known test failures).

## 11. Troubleshooting

| Symptom | Cause | Fix |
| --- | --- | --- |
| `Diff in <file>:<line>` in the Formatting step | Branch is not rustfmt-clean | Run §4, commit the patch |
| `fmt.patch` is empty | Already formatted | Nothing to do |
| `git apply` rejects `fmt.patch` | Branch moved after dispatch | Re-dispatch, re-apply |
| `signal: 9` / `Killed` / `could not compile ... (killed)` | OOM in a heavy codegen unit | Narrow the target (`-p apexkit-core`) or add `-j 2` to the step |
| `No space left on device` | `target/` + toolchain exceeded disk | Keep the "Free disk space" step; no `--all-features`, no release |
| `protobuf-src` build failure / `protoc not found` | `cmake` or `perl` missing | Confirm the deps step ran |
| `rav1e` panics: `Unable to run nasm` | avif encoder needs nasm | Deps step installs it; if it recurs, the step was skipped |
| `openssl-sys` build failure | Vendored OpenSSL needs perl + make | Same step |
| `failed to download` / `ort-sys` fetch error | Transient network | `gh run rerun <RUN_ID> --failed` |
| `error[E0xxx]` | Real compile error | Fix the code — this is the signal |
| `test result: FAILED` naming tests from §8 | Known pre-existing | Not yours; confirm against §8 |
| `test result: FAILED` naming anything else | You broke it | Fix it |
| `RuntimeError: ApexKit exited early` / `did not become ready` | Debug binary crashed on boot; the harness prints its log tail | Read that tail — usually a `static/` asset or an env default |
| `pytest` skips: "no ApexKit binary available" | `APEXKIT_BIN` unset or build produced nothing | Check the `Build debug binary` step |
| Job "successful" but the Tests step is red | `continue-on-error` (§3) | Read the failures, compare with §8 |

## 12. Branch, commit, PR

- Branches: `openhands/<topic>` or `dev/<topic>` so the workflow fires.
- Never push directly to `main`; land work through a branch (this repo merges with
  `--no-ff`).
- One PR per task. If a PR exists for the branch, push more commits instead of opening
  another.
- Do not mark a PR ready for review unless asked.
- Commit messages: imperative subject, explain *why* in the body, and add
  `Co-authored-by: openhands <openhands@all-hands.dev>`.

## 13. Repository layout

- `crates/apexkit-cli` — binary entry point (`apexkit`), `clap` CLI, default feature `onnx`.
- `crates/apexkit-api` — Axum HTTP/gRPC server, GraphQL, OpenAPI; `build.rs` compiles
  `proto/replication.proto` with `protobuf-src`.
- `crates/apexkit-core` — DB traits, scripting (rquickjs/Boa), Tantivy search, crypto, S3.
- `crates/apexkit-vector` — Candle + `ort` embedding/vector index.
- `admin-ui/` (`apex-kit/admin-ui/*`) — React 19 + Vite + Tailwind dashboard; all checks run
  locally (§6).
- `apexkit_tools/test/pysuite/` — 127 pytest tests that boot a prebuilt binary (CI only, §7).
- `.github/workflows/openhands-dev.yml` — the pipeline (§3).
- `.github/workflows/cargo-fmt-patch.yml` — manual formatter that returns a patch (§4).
- `.github/workflows/build.yml` — release builds on `v*` tags only. Not a debug tool.
