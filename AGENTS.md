# AGENTS.md

Persistent working notes for AI agents on **apex-kit** (private repo: `deniskipeles/apex-kit`).

## 1. Hard rules — read this first

1. **NEVER install Rust/Cargo** on the local machine (`rustup`, `apt install cargo`, etc.).
2. **NEVER run `cargo` locally** — not `cargo check`, not `cargo build`, not `cargo test`.
   Compiling this workspace locally OOMs the box and produces no useful signal.
3. **NEVER build in release mode while debugging.** Release builds take 30+ minutes and
   tell you nothing that `cargo check` or a debug build does not.
4. **All Rust compilation and every test that runs the binary happen on GitHub Actions.**
   That is the only supported verification loop: you push, you watch, you read the logs,
   you fix.
5. **Python tests run against the *debug* binary, never release.** The debug build is fast
   and ~900 MB; release is not a debug tool.

Allowed locally: reading/editing code, `rg`/`grep`/`find`, `git`, `gh`, YAML/JSON linting,
and **all `admin-ui/` work** — it is plain JS/TS, so lint, typecheck and build locally
whenever you touch it (see §2.1).


## 2. The CI loop (use this for every change)

The check workflow is [`.github/workflows/openhands-dev.yml`](.github/workflows/openhands-dev.yml).
It runs two jobs on `ubuntu-latest` (4 vCPU / 16 GB RAM) and triggers on pushes to branches
matching `openhands/**` or `dev/**` (plus manual dispatch):

| Job | Stage | What it proves |
| --- | --- | --- |
| `check` | 1. `cargo fmt --all -- --check` | The tree is rustfmt-clean |
| `check` | 2. `cargo check --workspace --all-targets` | Everything compiles, including tests/benches |
| `check` | 3. `cargo test --workspace` | The Rust tests pass (**report-only for now**, see below) |
| `pysuite` | 4. `cargo build -p apexkit-cli` (debug) | The binary builds |
| `pysuite` | 5. `pytest -q` | The 127-test Python suite passes against that binary |

`fmt` and `check` are hard gates: each step fails the job. The `cargo test` step currently
runs with `continue-on-error: true` because 16 tests fail on `main` for pre-existing reasons
(listed in §2.3), so a red test stage must not block the Python suite. `pysuite` declares
`needs: check`, so it only runs after fmt and check pass.

When the test baseline is green: delete `continue-on-error` and add `needs: tests` so tests
gate `pysuite`, which is the intended final ordering.

```bash
# 1. Always work on a branch that matches the trigger pattern
git checkout -b openhands/<short-topic>

# 2. Push the fix
git add -A && git commit -m "<what changed>" && git push -u origin openhands/<short-topic>

# 3. Find and watch the run started by that push
gh run list --branch openhands/<short-topic> --limit 5
gh run watch <RUN_ID> --exit-status        # follows live, exits non-zero on failure

# 4. Read the failure — do not guess
gh run view <RUN_ID> --log-failed          # only the failing step's log
gh run view <RUN_ID> --log-failed | tail -n 200

# 5. Re-run only failed jobs after an infra flake (OOM, network, runner hiccup)
gh run rerun <RUN_ID> --failed
```

`gh` is authenticated via the `GITHUB_TOKEN` environment variable, so export it first if a
command complains about auth: `export GH_TOKEN="$GITHUB_TOKEN"`.

### 2.1 Admin UI — run this locally

`admin-ui/` is plain TypeScript/React, so do not push and wait for CI to lint it. Run it
here whenever you touch it, before you push:

```bash
cd admin-ui
npm ci                 # once, or after package.json changes
npm run lint           # eslint --max-warnings 0: warnings are failures too
npx tsc --noEmit       # typecheck; the `build` script is vite-only and does NOT typecheck
npm run build          # proves the bundle still builds
```

There is no unit-test runner wired up (`npm test` does not exist). "Tested" for the UI means
lint + typecheck + build.

**Known baseline on `main` (2026-12-17) — lint and typecheck are not clean yet:**

| Check | Baseline | Notes |
| --- | --- | --- |
| `npm run build` | **passes** | The reliable gate; vite build takes ~5 s |
| `npm run lint` | **fails**: 11 errors, 566 warnings | Mostly `no-case-declarations`; `--max-warnings 0` makes the warnings fatal |
| `npx tsc --noEmit` | **fails**: 26 errors | Concentrated in `src/lib/apiClient.ts` |

So the bar is **no new problems**, not a clean run. Compare before/after:

```bash
npm run lint > /tmp/lint.after 2>&1; npx tsc --noEmit > /tmp/tsc.after 2>&1
grep -cE '^\s+[0-9]+:[0-9]+\s+error' /tmp/lint.after   # must not exceed 11
grep -c 'error TS' /tmp/tsc.after                      # must not exceed 26
```

Fix anything you introduce. Do not mass-fix the existing backlog in an unrelated change, and
never silence rules with blanket `eslint-disable`. CI does not lint the UI, so nothing else
catches a regression here.

### 2.1b Formatting Rust code — you cannot run rustfmt locally

`cargo fmt --all -- --check` is the first gate, so unformatted Rust fails the whole
pipeline before anything compiles. You have no rustfmt here, so:

- Write rustfmt-style code by hand (4-space indent, trailing commas, wrapped arguments at
  100 cols). Most of the historical drift was long `set_config(...)`/builder calls in tests.
- If the gate still fails, do **not** hand-edit the 21 files it names. Let CI format your
  branch and apply its patch, which guarantees the exact rustfmt version the gate uses:

```bash
gh workflow run cargo-fmt-patch.yml --ref openhands/<topic>
gh run list --workflow=cargo-fmt-patch.yml --limit 1        # wait for it
gh run download <RUN_ID> -n fmt-patch -D /tmp/fmt
git apply /tmp/fmt/fmt.patch && git commit -am "style: cargo fmt"
```

`cargo-fmt-patch.yml` is a manual (`workflow_dispatch`) tool, not part of the pipeline. It
formats whatever ref you dispatch it on, so run it on your own branch.

### 2.2 Python suite — CI only, debug binary only

The suite lives in `apexkit_tools/test/pysuite` and drives a **prebuilt** binary: it copies
the binary to a temp dir, boots it on a free port, and hits the HTTP API. It never builds.

- It runs in the `pysuite` job, which needs `check` to be green first: `cargo build -p
  apexkit-cli` (debug), then `pytest -q` with `APEXKIT_BIN` pointing at
  `target/debug/apexkit-cli`.
- Measured on `ubuntu-latest`: the debug binary is **1.3 GB** (default debug info; `~900 MB`
  is the ballpark only if debug info is stripped), the cold debug build is ~8 minutes, and
  the 127 tests run in ~80 seconds.
- **Never** run it locally and **never** point it at a release binary. If you need it here,
  that means the environment has a binary from CI — otherwise it must wait for a run.
- To narrow a CI run while debugging, temporarily add `-k <expr>` or a test path to the
  `pytest` step (e.g. `pytest -q test_smoke_binary.py`), then revert before merging.
- To read a failure: `gh run view <RUN_ID> --log-failed` shows the pytest traceback plus the
  server's own log tail, because `harness.py` surfaces it on boot failure.


**Iteration etiquette**

- Fix one cause per push. Cold-cache compiles are expensive; batching unrelated guesses
  wastes 10+ minutes per attempt and muddies the signal.
- Keep pushing to the same branch — never open a new branch or PR per attempt.
- If a run is queued/running and you already know the fix, just push; `concurrency` cancels
  the superseded run automatically.
- Never conclude "it works" without a green run. Local reasoning is not verification.

### 2.3 Known failing Rust tests (16) — do not re-diagnose these

`cargo test --workspace --no-fail-fast` on `main` (2026-12-17) reports 16 failures. Four more
were fixed as stale expectations: `admin_users_requires_admin` and
`create_collection_requires_auth` (403 not 401), `admin_logs_listing` (queried `type=system`
after writing an audit row), `graphql_status_query_works` (`_status` -> `status`).

| Test(s) | File | Observed |
| --- | --- | --- |
| 7 search tests (`index_and_search_returns_matching_record`, `upsert_replaces_previous_document`, `delete_record_removes_from_index`, `index_batch_indexes_all_records`, `instant_search_returns_scored_snippets`, `numeric_field_is_searchable`, `search_is_prefix_and_case_insensitive`) | `apexkit-core/tests/search_test.rs` | Index returns 0 hits; the whole tantivy path fails, not one case |
| `cors_preflight_allows_configured_methods`, `compression_negotiation_works`, `rate_limit_headers_are_present`, `tenant_header_for_unknown_tenant_returns_not_found` | `apexkit-api/tests/middleware_test.rs` | 405 on preflight, 500 on compressed response, missing rate-limit headers, 500 instead of 404 for unknown tenant |
| `metrics_endpoint_responds`, `openapi_spec_is_served` | `apexkit-api/tests/system_routes_test.rs` | 501 from `/metrics`, non-JSON body from the OpenAPI route |
| `test_policy_sql_compilation`, `test_log_directive_policies` | `apexkit-core/tests/policies.rs` | Compiled SQL shape drifted (`NOT (...)` handling) |
| `local_storage_list_prefix_finds_files` | `apexkit-core/tests/realtime_storage_test.rs` | `NotFound` on a path the test assumes exists |

The middleware and search failures look like real behaviour bugs, not stale expectations, so
they need product decisions rather than blind test edits. **Rule: never make the suite green
by adding `#[ignore]` or loosening assertions without saying so explicitly.** Instead, diff
your run's failing set against this list; anything new is yours to fix.

## 3. Why CI instead of local builds

This workspace pulls in `ort`/ONNX Runtime, `candle`, `wasmtime`, `tantivy`, `oxc`,
`rquickjs`, vendored OpenSSL (`native-tls-vendored`), `rusqlite` bundled SQLite, and
`protobuf-src` (builds `protoc` from source via CMake). That graph needs several GB of RAM
and disk per compile; on a dev container it dies with `signal: 9 (SIGKILL)` / OOM or
`No space left on device`. GitHub runners have the RAM, and the workflow frees disk and
caches the registry + `target` between runs.

## 4. Workflow behavior notes

- Cache: `Swatinem/rust-cache@v2` with `save-if: true`. The cache is saved on every branch
  so the next push on that branch reuses the previous compile. Do not set `save-if` back to
  `main`-only — that makes every debug push a cold rebuild.
- Do not add `cache-on-failure: true`. GitHub caches are immutable per key, so a run that
  dies early (e.g. missing system lib) permanently claims the key with a partial `target/`
  and every later run recompiles the rest. Only green runs may seed the cache.
- If the cache ever looks poisoned (warm runs still take ~13 min), wipe and re-seed:
  `gh cache delete --all`, then push to a branch and let one green run finish.
- Each job keeps its own cache (`...-check-...` 1.19 GiB, `...-pysuite-...` 1.76 GiB). The
  repo budget is 10 GiB; if it fills, `gh cache list` then `gh cache delete <id>`.
- `CARGO_INCREMENTAL=0` keeps `target/` small in CI; incremental compilation only helps
  repeated local compiles, which we never do.
- `CARGO_TERM_COLOR=never` keeps logs plain so failures are easy to read and grep.
- Default features only. Do **not** add `--all-features` (pulls `cuda`, which no runner has)
  and do not add `--release` to this workflow.
- Timings on `ubuntu-latest` with the full pipeline: `check` (fmt + check + cargo test)
  ~10 min warm — `cargo test` is now the bulk of it, since it links every test binary;
  `pysuite` ~6.5 min, of which ~80 s is pytest. Fully cold, `check` was 10m35s and `pysuite`
  12m58s before the test stage existed. Timeouts: 90 min (`check`), 120 min (`pysuite`).
- Both jobs share one `concurrency` group, so a new push cancels the previous run of both.
- System packages the check needs: `cmake` + `perl` (protobuf-src / vendored OpenSSL build
  scripts), `nasm` (`rav1e`, pulled in by `image`'s `avif-encoder`, panics without it),
  `pkg-config`, `libssl-dev`. If a new dependency adds a C/asm build script, add the tool
  to that step rather than disabling features.
- Verified: run `50076873303` cold 13m14s (seeded the 1.19 GiB `check` cache), run
  `50079918485` warm 3m54s. `pysuite` verified by run `50116598865` — both jobs green,
  127 tests passed.

## 5. Reading failures: common causes

| Symptom in log | Cause | Fix |
| --- | --- | --- |
| `signal: 9` / `Killed` / `error: could not compile ... (killed)` | OOM during a heavy codegen unit | Reduce parallelism: run the step with `-j 2`, or narrow the target (`-p apexkit-core`) to isolate the crate |
| `No space left on device` | `target/` + toolchain exceeded disk | Keep the "Free disk space" step; avoid caching docs/`--all-features` |
| `failed to run custom build command for protobuf-src` / `protoc not found` | CMake/perl missing or protoc build failed | Confirm the "Install system dependencies" step ran (`cmake`, `perl`) |
| `rav1e` panics: `Unable to run nasm` | `image`'s avif encoder needs nasm | Already installed in the deps step; if it recurs, the apt step was skipped |
| `openssl-sys` build failure | vendored OpenSSL needs perl + make | Same step; add `nasm` only if a target actually requires it |
| `failed to download` / `ort-sys` fetch errors | Transient network | `gh run rerun <RUN_ID> --failed` |
| `error[E0xxx]` | Real compile error | Fix the code; this is the signal you came for |
| `RuntimeError: ApexKit exited early` / `did not become ready` | The debug binary crashed on boot; the harness prints its log tail | Read that tail — usually a missing `static/` asset or a bad env default |
| `pytest` skips with "no ApexKit binary available" | `APEXKIT_BIN` not set or the build step produced no binary | Check the `Build debug binary` step; the path is `target/debug/apexkit-cli` |
| `No space left on device` in `pysuite` | 900 MB debug binary + debug `target/` | Keep the disk-free step; do not add `--all-features` or release builds |
| Warning-only output, exit 0 | Success | Read warnings; fix anything you introduced |

## 6. Branch, commit, and PR conventions

- Branches: `openhands/<topic>` or `dev/<topic>` so the check workflow fires.
- Never push directly to `main`.
- One PR per task. If a PR already exists for the branch, push more commits to it rather
  than opening another.
- Do not mark a PR ready for review unless asked.
- Commit messages: imperative subject, explain *why* in the body. Add
  `Co-authored-by: openhands <openhands@all-hands.dev>`.

## 7. Repository layout (orientation)

- `crates/apexkit-cli` — binary entry point (`apexkit`), `clap` CLI, default feature `onnx`.
- `crates/apexkit-api` — Axum HTTP/gRPC server, GraphQL, OpenAPI; `build.rs` compiles
  `proto/replication.proto` with `protobuf-src`.
- `crates/apexkit-core` — DB traits, scripting (rquickjs/Boa), Tantivy search, crypto, S3.
- `crates/apexkit-vector` — Candle + `ort` embedding/vector index.
- `admin-ui/` (i.e. `apex-kit/admin-ui/*`) — React 19 + Vite + Tailwind dashboard. All of it
  is linted/typechecked/built locally, see §2.1.
- `.github/workflows/build.yml` — release builds on `v*` tags only. Not a debug tool.
- `.github/workflows/openhands-dev.yml` — the `check` + `pysuite` jobs described above.
- `apexkit_tools/test/pysuite/` — 127 pytest tests that boot a prebuilt binary (CI only).
