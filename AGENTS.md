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
8. [Test baseline and the bug classes behind it](#8-test-baseline-and-the-bug-classes-behind-it)
9. [Why nothing is built locally](#9-why-nothing-is-built-locally)
10. [Workflow internals](#10-workflow-internals)
11. [Troubleshooting](#11-troubleshooting)
12. [Branch, commit, PR](#12-branch-commit-pr)
13. [Repository layout](#13-repository-layout)
14. [Documentation surface](#14-documentation-surface)
15. [SQL storage invariants](#15-sql-storage-invariants)
16. [Query engine v2](#16-query-engine-v2)
17. [Scripting sandbox](#17-scripting-sandbox-node-compatibility-and-the-network-guard)
18. [Releases](#18-releases)
19. [Embedded docs and the apexkit-docs webhook](#19-embedded-docs-and-the-apexkit-docs-webhook)

## 1. Hard rules

1. **Never install Rust, Cargo or rustup here.** Their absence is deliberate: with no
   `cargo` on `PATH` nobody can run it by accident. Do not "just quickly" install it to
   format or check something.
2. **Never run `cargo` locally** — not `check`, `build`, `test`, `fmt`, `clippy`, `run`.
   This workspace OOMs the box (`signal: 9`) or fills the disk before it finishes.
3. **Never build release while debugging.** Release takes 30+ minutes and tells you nothing
   that `cargo check` or a debug build does not.
4. **All Rust compilation and every test that runs the binary happen on GitHub Actions**
   (`.github/workflows/openhands-dev.yml`, "OpenHands Rust Check"). Push, watch the run,
   read the log, fix. That is the whole loop; §5 has the commands.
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
| 3 | `apexkit_tools/packages/**` (JS SDK, CLI) | `npm run lint`, `npm test`, `npm run build` in the package directory | Nothing in CI — you are the gate |
| 4 | Tests | Read §8 first; any failure is yours, the stage is a hard gate | Pipeline stage 3 |
| 5 | `apexkit_tools/test/pysuite/` | Expect them to run in stage 5 only | `pysuite` job |
| 6 | Only docs/YAML | Nothing to run | — |

Then commit, push to an `openhands/**` or `dev/**` branch, and watch (§5). A change is not
verified until the run is green.

## 3. The pipeline

[`.github/workflows/openhands-dev.yml`](.github/workflows/openhands-dev.yml) runs on pushes
to `openhands/**` and `dev/**` (plus manual dispatch), on `ubuntu-latest` (4 vCPU / 16 GB).

**Markdown-only pushes skip the pipeline** (`paths-ignore: '**/*.md'`): docs cannot change
compiled behaviour, so there is nothing to verify. A push that mixes docs with code still
runs, because GitHub skips only when every changed path is ignored. The trade-off is that a
docs-only branch reports no checks, so never list this workflow as a *required* status check
for markdown-only work — it would block the PR forever.

| Job | Stage | Command | Status |
| --- | --- | --- | --- |
| `check` | 1 | `cargo fmt --all -- --check` | **hard gate** |
| `check` | 2 | `cargo check --workspace --all-targets` | **hard gate** |
| `check` | 3 | `cargo test --workspace --no-fail-fast` | **hard gate** |
| `pysuite` | 4 | `cargo build -p apexkit-cli` (debug) | **hard gate** |
| `pysuite` | 5 | `pytest -q` (144 tests, `APEXKIT_BIN=target/debug/apexkit-cli`) | **hard gate** |

Stages 1–3 are sequential steps of one job: each fails the job, so a later stage never runs
on a broken earlier one. `pysuite` declares `needs: check`, so it only runs after the `check`
job passes.

**Stage 3 was report-only until 2026-12-18**, while 16 tests failed on `main` for
pre-existing reasons. That baseline is now green (§8) and `continue-on-error` is gone, so
every stage hard-gates the next and `pysuite` (`needs: check`) only runs after the whole
Rust suite passes. `--no-fail-fast` stays: one run still lists every failure instead of
stopping at the first binary.

**Tests must exercise the production stack.** `app_router` is the bare router; the CORS,
rate-limit, compression and tracing layers live in `production_router`. Drive the latter
(`fresh_app_production` in `crates/apexkit-api/tests/common/mod.rs`) for anything that
asserts on those layers, and send requests through `send_req`, which injects the loopback
`ConnectInfo` that handlers and the rate limiter extract. A raw `oneshot` without
`ConnectInfo` returns 500, not the status you are testing.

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
# Nothing listed after a markdown-only push is correct: `paths-ignore` skipped it (§3).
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

**Baseline on `main` (2026-12-24) — all three checks are green:**

| Check | Baseline | Notes |
| --- | --- | --- |
| `npm run build` | **passes** | Vite only, ~5 s |
| `npm run lint` | **passes** | `--max-warnings 0`, so any warning is a failure |
| `npx tsc --noEmit` | **passes** | The `build` script does not typecheck; this is the only gate |

The bar is a clean run: fix what you introduce, and never silence rules with blanket
`eslint-disable`. Nothing in CI catches a UI regression.

Two traps that cost a debugging session each:

- **Unstable setters loop fetches.** `usePagination` used to return a fresh `goToPage` on
  every render, so a page that listed `setPage` in an effect dependency re-armed the effect
  on *every* render — `UsersListPage` refetched the user list every 500 ms forever. The hook
  now `useCallback`s its setters; keep it that way, and never put a value you write inside the
  effect back into that effect's dependencies.
- **One effect, not two.** `UsersListPage` had a "debounce search" effect and a "page
  changed" effect that both called the same fetch. Now a single effect keyed on the memoised
  fetcher debounces typing (`search ? 500 : 0`) and fetches paging immediately; resetting the
  page on a keystroke lives in `onChange`, where it cannot feed the effect.

## 7. Python suite (CI only, debug binary)

`apexkit_tools/test/pysuite/` holds 144 pytest tests that drive a **prebuilt** binary: they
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
- Known flake: `local_storage_save_get_delete` in `crates/apexkit-core/tests/`
  `realtime_storage_test.rs` intermittently reads back an empty file straight after
  `save()` returned `Ok`. It is unrelated to scripting work and passes on rerun
  (`gh run rerun <id> --failed`); do not chase it as a regression.

## 8. Test baseline and the bug classes behind it

`cargo test --workspace --no-fail-fast` is **green** as of 2026-12-18. The 16 failures that
used to sit on `main` were real bugs, not stale expectations, so knowing the classes helps
you recognise the next instance of each.

| Class | Symptom | Root cause | Where |
| --- | --- | --- | --- |
| Stale search reader | Every search right after an index call returns 0 hits | Reader used `ReloadPolicy::OnCommitWithDelay` (~2 s); no reload after commit | `apexkit-core/src/search/engine.rs` |
| Unstemmed query | Inflected query (`running`) misses an indexed `Running` | Index uses the `en_stem` analyzer, query side did not stem | `apexkit-core/src/search/reader.rs` |
| `$nin` logic | A deny-listed value passes the policy | Compiled to `NOT (a AND NOT b)` = `(NOT a) OR b`; each element must be negated and AND-ed | `apexkit-core/src/query/filter.rs` |
| Missing parent dir | Saving a key with a slash (`a/one.txt`) fails `NotFound` | `LocalStorage::save` never created the parent directory | `apexkit-core/src/storage/local.rs` |
| Bare router in tests | CORS 405, no rate-limit headers, no gzip, 501 from `/metrics` | Tests drove `app_router` (no production layers) and left `metrics: None` | `apexkit-api/tests/*` |
| Missing `ConnectInfo` | 500 where the handler should answer 401/404 | `oneshot` without the extension that socket servers inject | `apexkit-api/tests/middleware_test.rs` |

Two rules that follow from this:

- **Prefer behaviour over string assertions.** The policy tests matched compiled SQL
  substrings and broke on every formatting change. They now execute the SQL against an
  in-memory SQLite `_records` table and assert the matched rows.
- **A failure is a bug report until proven otherwise.** Check the production code before
  editing the assertion; five of the six classes above were product bugs.

The OpenAPI document is split the same way on all three routers: `/openapi.json` serves the
Scalar UI page, `/scalar-openapi.json` serves the JSON spec.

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
  (first `pysuite`, 137 passed), `50132217109` (full pipeline green while reporting the 16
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
| Tests fail | §8 | Read the failure, fix the code, not the assertion |

## 12. Branch, commit, PR

- Branches: `openhands/<topic>` or `dev/<topic>` so the workflow fires.
- Never push directly to `main`; land work through a branch (this repo merges with
  `--no-ff`).
- One PR per task. If a PR exists for the branch, push more commits instead of opening
  another.
- Do not mark a PR ready for review unless asked.
- Commit messages: imperative subject, explain *why* in the body, and add
  `Co-authored-by: openhands <openhands@all-hands.dev>`.
- `Cargo.lock` is committed and CI runs `--locked`. Changing any `Cargo.toml`
  therefore needs a matching lock update: push the branch, let
  `.github/workflows/lockfile.yml` resolve the graph (about 15 s, no
  compilation), download the `Cargo.lock` artifact, and commit it. A red
  `--locked` failure means exactly that step was skipped.

## 13. Repository layout

- `crates/apexkit-cli` — binary entry point (`apexkit`), `clap` CLI, default feature `onnx`.
- `crates/apexkit-api` — Axum HTTP/gRPC server, GraphQL, OpenAPI; `build.rs` compiles
  `proto/replication.proto` with `protobuf-src`.
- `crates/apexkit-core` — DB traits, scripting (rquickjs + Oxc), Tantivy search, crypto, S3.
  Query dialects live in `query/` (`builder.rs`/`processor.rs` = v1, `v2/` = the typed
  compiler, `filter.rs` = the shared filter DSL, `params.rs` = named parameters).
- `crates/apexkit-vector` — Candle + `ort` embedding/vector index.
- `admin-ui/` (`apex-kit/admin-ui/*`) — React 19 + Vite + Tailwind dashboard; all checks run
  locally (§6); `dist/` is copied into `static/dashboard/` and embedded with `rust-embed`.
- `apexkit_tools/test/pysuite/` — 144 pytest tests that boot a prebuilt binary (CI only, §7).
- `.github/workflows/openhands-dev.yml` — the pipeline (§3).
- `.github/workflows/cargo-fmt-patch.yml` — manual formatter that returns a patch (§4).
- `.github/workflows/build.yml` — release builds on `v*` tags only. Not a debug tool.
- `.github/workflows/lockfile.yml` — resolves the dependency graph and uploads
  `Cargo.lock`; the only way the lock is ever regenerated (§12).
- `README.md`, `contributing.md`, `admin-ui/README.md`, `docs/**` — the documentation
  surface (§14). `docs/README.md` is the map of every page.
- `docs/v0_1_0/` — frozen snapshot of the integer-ID release. Never edit it.

## 14. Documentation surface

Docs are part of the change, not an afterthought. When code moves, update the page that
promises the old behaviour in the same commit.

| Doc | Covers | Touch it when |
| :--- | :--- | :--- |
| `README.md` | product pitch, quickstart, API-doc endpoints, tests & CI | a user-visible feature, endpoint or workflow changes |
| `contributing.md` | setup, branch strategy, coding guidelines, testing, PR checklist | the pipeline, formatting or test commands change |
| `admin-ui/README.md` | dashboard dev loop, checks, `static/dashboard` embedding | frontend scripts or asset wiring change |
| `docs/README.md` | the page map: every section and page with a one-line summary | a page is added, moved, renamed or retired |
| `docs/getting-started/*` | install, first collection, dashboard tour, deployment | onboarding or deployment steps change |
| `docs/guides/*` | REST/GraphQL/realtime/storage/multi-tenancy/AI/tenancy, the query dialect, internals | an API contract or documented behaviour changes |
| `docs/guides/query-engine.md` | the ApexQuery v2 dialect: dispatch rule, sources, filters, aggregates, windows, CTEs, expands, limits, v1 migration | a v2 field, operator, limit or exec-mode rule changes |
| `docs/api/*` | REST, GraphQL and the JavaScript SDK | a route, resolver or SDK call changes |
| `docs/frameworks/*` | React, Vue, Svelte and Angular integration | a client-side auth or data-fetch pattern changes |
| `docs/examples/*` | complete app walkthroughs | a documented app pattern stops working |
| `docs/reference/*` | CLI surface, `_docs` search, BaaS comparisons | a subcommand, flag, the docs pipeline or a comparison claim changes |
| `docs/scripting-engine/*` | the scripting runtime: lifecycle, every global, Node modules, network guard, limits, migration | anything in `crates/apexkit-core/src/scripting/` changes |
| `docs/sdk/*` | typed SDK reference: one page per namespace (`auth`, `collections`, `files`, `scripts`, `ai`, `realtime`, `admin-system`) plus `types.md`, indexed with a method table in `docs/sdk/README.md` | an SDK method, option or operator changes |
| `apexkit_tools/packages/apexkit-js-sdk/README.md` | the npm landing page; every sample in it must run | a documented SDK call is renamed or removed |
| `crates/apexkit-vector/guide.md` | vector crate internals and caveats | embedding models or the index change |
| `hosting/README.md` | cloud/single-node hosting, backup/restore | deployment or lifecycle behaviour changes |
| `AGENTS.md` (this file) | the CI loop, bug-class baseline, hard rules | the pipeline or the test baseline changes |

Rules for doc edits:

1. **Verify before you write.** Read the handler, the query builder or the test that proves
   the claim. Do not document a route you have not seen registered in
   `crates/apexkit-api/src/server/router.rs`, or an operator you have not seen in
   `crates/apexkit-core/src/query/filter.rs`.
2. **Endpoints live where the router mounts them.** Root docs endpoints are `/openapi.json`
   (Scalar UI) and `/scalar-openapi.json` (raw JSON); the same pair is nested under
   `/tenant/{tenant_id}/` and `/sandbox/{session_id}/`. System endpoints are `/healthz`,
   `/version`, `/metrics`.
3. **Prefer tables for endpoint and operator lists.** They stay readable in a diff and are
   easy to check against the router.
4. **No changelog prose in docs.** State current behaviour; the git history holds the rest.
5. **`docs/v0_1_0/` is frozen.** If a v0.1 claim is wrong, add a note in the current page
   instead of editing the snapshot.
6. **SDK docs are exhaustive.** Every public method in
   `apexkit_tools/packages/apexkit-js-sdk/src/index.ts` appears in the page that owns its
   namespace, and the method index in `docs/sdk/README.md` lists it. Adding or renaming a
   method without the matching doc edit breaks that contract.
7. **Docs-only commits need no CI run.** Rust and the Python suite cannot be affected by
   markdown, and `paths-ignore` now enforces that: a markdown-only push produces no run at
   all, so an empty `gh run list` after such a push is the expected result, not a failure.

## 15. SQL storage invariants

Uniqueness lives in `data.db`, not in Rust. Read this before touching
`database/sqlite/{setup,utils}.rs` or the record write path.

**System names are `_`-prefixed.** Everything the engine reserves in `data.db`
carries the prefix: the `_records` and `_collections` tables, and the
`_id`, `_collection_id`, `_data`, `_created`, `_updated`, `_name`, `_schema`,
`_index_key` columns. A user field named `id`, `data` or `created` therefore
never shares a name with a system column. Write new SQL against these names; the
only place that maps a user-facing name (`id`, `created`, `updated`) onto a
column is `query/filter.rs::column_sql` and `query/v2/compiler.rs::default_projection`.

`setup_data` renames a pre-prefix database in place on first boot
(`migrate_legacy_data_names`), so `records`/`collections` never survive a start.

**Indexes, not a side table.** A schema's constraints are compiled to partial
expression indexes on `_records`. `_unique_values` is dropped at boot; there is no
`enforce_uniqueness`, `commit_uniqueness`, `check_conflict` or
`serialize_unique_val` any more. SQLite rejects the duplicate inside the
statement that would have written it, so a failed write changes nothing and
needs no compensating rollback.

| Prefix | Source | Unique |
| :--- | :--- | :--- |
| `idx_u_` | field `unique: true` | yes |
| `idx_ru_` | relation `relation_type: "one"` | yes |
| `idx_c_` | `composite_unique` tuple, FNV-1a hash of the field uids | yes |
| `idx_n_` | field or relation `sql_indexed` | no |

Every index is partial on `_collection_id = <id>` (two collections may hold the
same value) and the UNIQUE ones also require `json_extract(_data, '$.field') IS
NOT NULL` (a missing value never collides). Values are compared with SQLite's
own type ordering, so `42` and `"42"` stay distinct — the same rule the old Rust
comparison used.

**The ledger.** `_applied_indexes(index_name, collection_id, kind, fields)` is
the source of truth for what exists. `fields` is the JSON array of field names,
and it is why renames work: the index name comes from the stable field `uid`, so
a rename keeps the name and `CREATE INDEX IF NOT EXISTS` would silently leave
the expression pointing at the old JSON path. The planner compares the stored
field list and rebuilds when it differs.

**Where reconciliation runs.** `create_collection` and `update_collection` (via
`reconcile_indexes_for`), `setup_data` for every existing collection at boot
(idempotent, failures logged not fatal), sandbox load in
`workspaces_manager/sandbox.rs`, and `delete_collection`, which drops the
indexes by name because SQLite cascades rows, not DDL.

**Deadlock rule.** `data_batcher` and `get_data_read()` share one
`Arc<Mutex<Connection>>`. Plan on the read connection, drop the guard, then apply
through the write manager. Holding the guard across a write deadlocks.

**Errors.** `UNIQUE constraint failed` → `409 Conflict`, `FOREIGN KEY constraint
failed` → `400`, mapped in `api/data/records.rs::map_write_error`. Note that
`#[utoipa::path]` must stay adjacent to its handler: a helper inserted between
them makes utoipa parse the helper as an endpoint.

**Relations are derived, not written.** `_relations` is a projection of the
record payload, maintained by triggers, and there is no `sync_relations` any
more. Its shape is `(origin_col_id, origin_rec_id, rel_name, target_col_id,
target_rec_id)` with the natural key as PRIMARY KEY — no surrogate `id`, no
`properties`. A trigger cannot read a collection's JSON schema, so the targets
live in `_relation_fields(collection_id, rel_name, target_col_id)`, which the
same reconcile step that manages indexes fills in (target collections resolve by
name or by id).

| Trigger | Effect |
| :--- | :--- |
| `trg_relations_on_insert` | rows from `json_extract(NEW._data, '$.rel')` |
| `trg_relations_on_update` | delete this record's rows, re-derive them |
| `trg_relations_on_delete` | drop the rows on both sides |
| `trg_collection_cascade` | records, relation rows, field map in one statement |

Consequences that bite:

- A relation is read from the payload, so `0`, `null` and a missing key mean "no
  relation". `update_record` merges into the stored data, so omitting the field
  keeps the old link; clearing it needs an explicit `null`.
- An explicit `create_relation` row is not in the payload and is dropped the next
  time that record's data is rewritten. The payload wins.
- Array valued relation fields are not expanded. Validation rejects them.
- `ALTER TABLE ... RENAME` re-parses every trigger, so
  `migrate_relations_table` drops the relation triggers before rebuilding and
  `install_relation_triggers` recreates them. Without that, boot fails with
  `no such table: main._relations`.
- No foreign keys are declared yet: `ON DELETE CASCADE` would depend on
  `PRAGMA foreign_keys` being set on every connection, including the replication
  apply path. Cascades are triggers for now, and a relation may still point at a
  record that does not exist.

**Testing.** `crates/apexkit-core/tests/sql_index_test.rs` covers per-collection
scoping, NULL exclusion, composite tuples, relation uniqueness, rename rebuild,
drop-on-delete and the removed side table. Before spending a CI cycle on
generated SQL, run it against Python's `sqlite3` (3.46 here) — that is how the
partial-index predicates and the `jsonb_set`/`jsonb_remove` rename were checked.

**Not migrated yet.** `_relations` is still dual-written from `sync_relations`
and no foreign keys or triggers exist, so cascades are still done in Rust. When
that moves into SQLite, the reverse-expand query in
`database/sqlite/relations.rs` and the GraphQL relation expanders have to read
`_relations` directly instead of `json_each`.

## 16. Query engine v2

`POST /api/v1/query` (and `POST /api/v1/collections/{id}/query`) accept a second payload
dialect, `ApexQuery` v2. Both dialects go through `Db::query_engine_with_mode`; the
SQLite backend dispatches on `is_v2_query`.

- **AST** — `crates/apexkit-core/src/query/v2/ast.rs`. `V2Query` carries `from`/`collection`,
  `queries` (CTEs, incl. `@recursive`), `select`, `filter`, `groupBy`, `aggregate`,
  `having`, `window`, `orderBy`, `limit`, `offset`, `pipeline`, `expand`.
- **Compiler** — `crates/apexkit-core/src/query/v2/compiler.rs` (`V2Compiler`) emits one
  parameterised SQLite statement. Every user value goes through `ParamBag`, never string
  interpolation; identifiers are validated by `is_valid_ident`.
- **Wire format is camelCase** (`groupBy`, `orderBy`, `partitionBy`, `unionAll`); snake_case
  is accepted as a serde alias. A field that only matches one spelling fails *silently* —
  a query "works" but ignores the grouping or the sort. `camel_case_keys_are_accepted` in
  `ast.rs` guards this.
- **Exec mode is a Rust argument, never JSON.** `QueryExecMode::{HttpApi, PolicySubquery,
  TrustedScript}`. `@raw` and RLS bypass exist only for `TrustedScript`, and `$db.query`
  additionally requires a read-only statement.
- **RLS is compiled per collection** into an `{ALIAS}` template and applied to every
  `FROM _records <alias>`, so joins and CTE steps are filtered too. A non-root predicate of
  `1=0` masks rows instead of failing the request.
- **Expressions** use `json_extract(alias._data,'$.field')` so the partial expression
  indexes still apply, and numeric fields are `CAST(... AS REAL)` before comparison.
- **User-facing contract** — `docs/guides/query-engine.md`. Its `json` blocks are parsed by
  `documented_examples_parse` in `ast.rs`, so changing a payload shape without updating the
  guide fails `cargo test`.

Two traps worth remembering, both caught by the pysuite rather than `cargo test`:

| Symptom | Cause |
| --- | --- |
| `select: ["*"]` returns 400 `invalid identifier in '*'` | The per-collection handler injected `collection` (a v2 marker) into a v1 payload, silently switching compilers. It now injects `from` unless `is_v2_query` is true. |
| `select` + `groupBy` returns 400 | v2 rejected the combination. It now projects `select` and groups by `groupBy` keys, matching v1. |
| v1 payload with `system: true` returns 400 `unknown system table` | `filter` marks a payload as v2, and v2's `system` switches the *source* to a system table. The default projection already carries `id`/`created`/`updated`, so v1 callers should drop the flag (documented in the guide's migration section). |

## 17. Scripting sandbox: Node compatibility and the network guard

The user-facing reference for everything in this section is
`docs/scripting-engine/` (README, architecture, runtime-api, node-modules,
network-policy, sandbox-and-limits, migration-guide). Changing behaviour here
means changing those pages in the same commit — they are the contract tenants
read.

Scripts run in QuickJS. Compatibility with Node comes from the prelude in
`engine.rs` plus the virtual modules in `module_loader.rs`. Two rules govern
every change here.

**1. Nothing reaches the host.** Every virtual module is either an LLRT pure-JS
port (`buffer`, `crypto`, `events`, `path`, `url`, `util`, `stream/web`, pulled
from `awslabs/llrt` at tag `v0.9.0-beta`) or a shim written against the existing
`$fs` builtins (`fs`, `fs/promises`, `process`, `console`, `abort`). `node:` is
stripped from the specifier, then matched against `VIRTUAL_BUILTINS` or
`BLOCKED_BUILTINS` (`child_process`, `net`, `http`, `vm`, `worker_threads`, …),
which fail with "not available inside the ApexKit sandbox". `llrt_fetch` is not
used: the prelude `fetch` already owns the network path.

**2. `llrt_timers` is deliberately excluded.** Its `init` pushes a
`RuntimeTimerState` into a process-global `Vec` and never removes it, so a
server that creates a context per script leaks one entry per run. `setTimeout`,
`setInterval`, `setImmediate` and `queueMicrotask` live in the prelude instead,
built on `$util.sleep`. Do not re-add the crate without an upstream per-context
registry.

`llrt_*` crates are git dependencies, so `Cargo.lock` cannot be regenerated
here (no `cargo`). CI resolves the lock on the first run; if a lock diff shows up
in the logs, it is expected, not a failure.

### Network policy (`builtins/http.rs`)

`NetAccess` has three levels: `PublicOnly` (default), `LoopbackOnly` (a scoped
script calling its own `get_port()`), `All` (root, or an allowlist match).
Enforcement is deliberately redundant, because each layer alone is bypassable:

| Layer | Catches |
| :--- | :--- |
| `classify_url` pre-flight | literal IPs, bad schemes (`file://`) |
| `SsrfSafeResolver` (DNS) | names resolving into reserved space, rebinding |
| redirect `Policy::custom` | a public host 302-ing into metadata or loopback |

Reserved = loopback, RFC1918, link-local/metadata, CGNAT, ULA, multicast,
documentation and benchmarking ranges, plus `localhost`/`.local`/`.lan`/
`.internal` names. Clients are pooled in `HTTP_CLIENTS` under
`(access, redirect mode)` and the resolver carries the access level, so never
hand a pooled client to another scope. Loopback is permitted only for a name
that *is* loopback (`is_loopback_name`), which is what stops a redirect to
`rebind.example.com` resolving to `127.0.0.1`.

`APEXKIT_NET_DENY` always refuses; a non-empty `APEXKIT_NET_ALLOW` turns the
policy into a whitelist. Both are host suffixes and both apply to root scripts.

Remote `import "http(s)://…"` gets the literal-host check only
(`guard_remote_url`): `ureq` resolves and follows redirects itself, so that path
has no DNS or per-hop guard. Known gap, documented in
`docs/guides/edge-functions.md`.

Unit tests live in `http.rs::net_policy_tests`; end-to-end coverage (virtual
modules, blocked modules, blocked schemes, BOM handling) is in
`apexkit_tools/test/pysuite/test_scripting_sandbox.py`.

### CI notes

`.github/workflows/openhands-dev.yml` is the only place Rust gets compiled.
The order is fmt -> check -> tests, and `cargo fmt --check` runs first, so a
formatting diff hides every compile error: apply the printed diff and push
before reading anything else. A cold run takes about 21 min for the Rust job
and 18 min for the pysuite job; the cache stores registry and git sources only,
not build artifacts.

`cargo check` needs `rsa = "=0.10.0-rc.18"` and `pkcs1 = "=0.8.0-rc.4"` pinned
in `crates/apexkit-core/Cargo.toml`. Newer releases make
`pkcs1::RsaPublicKey` generic over the uint type and `llrt_crypto` stops
compiling with "type annotations needed".

## 18. Releases

`.github/workflows/build.yml` (`Build and Publish ApexKit`) is the only release path. It
compiles every artifact on its own native runner; nothing is cross-compiled from Linux any
more, so `build-all.sh` (zig, macOS SDK stubs, `cargo-zigbuild`) and `publish-hf.sh` are the
legacy local path. Do not run either of them here.

| Target | Runner | Profile | Features | Archive |
| --- | --- | --- | --- | --- |
| `x86_64-unknown-linux-gnu` | `ubuntu-24.04` | release / release-small | default (ONNX) | `.tar.gz` |
| `x86_64-unknown-linux-musl` | `ubuntu-latest` | release / release-small | `--no-default-features` | `.tar.gz` |
| `aarch64-unknown-linux-musl` | `ubuntu-24.04-arm` | release / release-small | `--no-default-features` | `.tar.gz` |
| `x86_64-pc-windows-msvc` | `windows-latest` | release / release-small | `--no-default-features` | `.zip` |
| `aarch64-apple-darwin` | `macos-15` | release / release-small | `--no-default-features` | `.tar.gz` |
| `x86_64-apple-darwin` | `macos-15-intel` | release / release-small | `--no-default-features` | `.tar.gz` |

The two glibc targets are pinned to `ubuntu-24.04` on purpose: a binary's minimum glibc is
whatever the runner has, and building on `ubuntu-latest` (26.04) produced archives that need
`GLIBC_2.43` and die on `ubuntu:24.04` with `version 'GLIBC_2.43' not found`. That is why the
runner is pinned: image `FROM ubuntu:24.04` can only use a gnu archive built on <= 24.04.

Which archive each image ships:

- `hosting/apexkit-host-free/hf` uses `-linux-gnu`: Hugging Face needs the default-feature
  build for the ONNX perf engine, and musl is `--no-default-features` (Candle only).
- every other Linux image uses `-linux-musl`: static, so it boots on any distro and survives
  a live upgrade without a glibc check.

If you move an image to gnu, its base image glibc must be >= the runner's, and the release
must have been built with the pinned runner.

Assets are named `apexkit-<target>-<perf|small>.<ext>`, so the README table and the release
must agree on the triple. Windows moved from `-windows-gnu` to `-windows-msvc` with beta.3:
the runner has MSVC, and mingw was only ever a workaround for cross-compiling from Linux.

- **Runner labels:** `macos-14` fails immediately ("configuration ... is not supported") and
  `macos-13` sits in the queue forever on this repo. Use `macos-15` (arm64) and
  `macos-15-intel` (x86_64); both were probed. `ubuntu-24.04-arm` works for the musl arm64
  build, which is why that target needs no cross linker.
- **Verifying before a tag:** `workflow_dispatch` runs the whole matrix but skips `publish`,
  which is gated on `refs/tags/v*`. Dispatch on `main`, fix failures, and only then tag: the
  tag run then restores the rust-cache that the dispatch run saved and finishes far faster.
- **Publishing:** the `publish` job creates the release in **this** repository
  (`deniskipeles/apex-kit`, public) with all 12 archives plus `checksums.txt`, using the
  default `GITHUB_TOKEN` and job-level `permissions: contents: write`. No PAT, and nothing is
  mirrored into another repo any more — the old `deniskipeles/apexkit` sync is gone, so
  `README.md`, the Dockerfiles and `hosting/**` are the single source of truth and must point
  their download URLs at `github.com/deniskipeles/apex-kit/releases/...`. Tags containing a
  `-` (e.g. `v0.1.0-beta.4`) publish as prereleases. `HF_TOKEN` is **not** configured, so the
  Hugging Face dataset is stale; do not point README links at it.
- **Toolchains the matrix needs:**
  - musl targets build with `cargo zigbuild` (zig 0.13.0). `tokenizers` pulls `esaxx-rs`,
    which is C++ and needs `musl-g++`; Debian has no musl C++ toolchain, and mixing glibc
    libstdc++ into a static musl binary does not link. Zig supplies the whole musl toolchain.
  - macOS needs `nasm` (`rav1e` panics without it on x86_64); Linux installs it too.
  - Windows needs `CMAKE_TOOLCHAIN_FILE` pointing at a file that pins
    `ABSL_MSVC_STATIC_RUNTIME`, `protobuf_MSVC_STATIC_RUNTIME` and
    `CMAKE_MSVC_RUNTIME_LIBRARY`. `protobuf-src` compiles protoc from source, and without
    the pin abseil links with `MDd` while protobuf/upb use `MTd` (LNK2038). The step also
    wipes `target/<profile>/build/protobuf-src` so cmake reconfigure picks the file up.
- **Cost:** a cold matrix run is roughly an hour of wall clock (12 parallel jobs, vendored
  OpenSSL dominates). Never iterate on a release run to debug Rust; use
  `OpenHands Rust Check` for that.
- **OpenGraph fonts:** the renderer loads only the two Roboto faces it downloads itself and
  no longer scans host fonts, so images are identical on every OS. If the download fails it
  warns and falls back to the host's first family; a "Roboto unavailable" warning means
  `fonts.gstatic.com` was unreachable, not a broken build.

## 19. Embedded docs and the apexkit-docs webhook

`crates/apexkit-api/src/docs_embed.rs` embeds `docs/**/*.md` with `rust-embed`
(`#[folder = "../../docs/"]`, relative to the crate). `docs/README.md` is the page map:
every section and page with a one-line summary, so a new page is added there first.
`seed_docs` in `crates/apexkit-api/src/lib.rs` runs on a detached task right after the
job queue starts, so it never delays HTTP binding:

- It creates the reserved `_docs` collection (`file_path` unique, `title`,
  `content` vectorized) with `read: public` and `create/update/delete: admin`.
- The sync is a diff: unchanged files are skipped, changed ones are rewritten,
  files no longer in the binary are deleted. `Job::GenerateEmbedding` is queued
  only when the content changed or `has_vector` is false for the active text
  model, so restarts do not re-embed the corpus.
- Existing rows are snapshotted before any delete. Paginating while pruning shifts
  offsets and silently skips rows.

`seed_default_scripts` seeds `apexkit-docs` (`visibility: public`) in place of the
old `apex-auth-roles` placeholder, which it deletes if present. `GET` on
`/api/v1/webhook/apexkit-docs` returns usage text, `POST {query, limit?}` returns
ranked matches from `$ai.embed` + `$db.records.searchVector("_docs", ...)`, and it
falls back to `$db.records.instantSearch` when the node has no embedder.

Things that bite:

- `$db` is registered in `DbMode::Scoped`, so `$db.records.*` take
  `(collection, ...)`. `$root.db` is `DbMode::Root` and takes a leading context id
  (`"root"`, `tenant:<id>`, `sandbox:<id>`) instead. Mixing the two silently
  resolves the wrong arguments.
- `QueryBuilder` treats a `from` starting with `_` as a raw system table. That is
  fine for `$db.records.*` and `/collections/_docs/*`, which resolve by name, but
  `$db.query({ from: "_docs" })` will not work.
- `Request.json()` in the QuickJS shim returns `{}` on malformed JSON instead of
  throwing, so validate fields rather than relying on a parse error.
- `Response` bodies that are strings are sent verbatim; objects get
  `application/json` from the API layer. Headers set in the script are honoured,
  lowercased.
- Moving a page changes its `_docs.file_path`, and the next boot prunes the old row
  and re-embeds the new one. That is the intended behaviour, not a leak: the diff
  keeps `file_path` as the identity.
- `docs/` is force-synced to the public download repo without `AGENTS.md`,
  `contributing.md` or the source tree, so a link out of `docs/` resolves in the
  repository and 404s on the mirror. Keep them to source pointers and put the
  user-facing path in prose.
