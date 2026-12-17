# AGENTS.md

Persistent working notes for AI agents on **apex-kit** (private repo: `deniskipeles/apex-kit`).

## 1. Hard rules — read this first

1. **NEVER install Rust/Cargo** on the local machine (`rustup`, `apt install cargo`, etc.).
2. **NEVER run `cargo` locally** — not `cargo check`, not `cargo build`, not `cargo test`.
   Compiling this workspace locally OOMs the box and produces no useful signal.
3. **NEVER build in release mode while debugging.** Release builds take 30+ minutes and
   tell you nothing that `cargo check` does not.
4. **All compilation and tests happen on GitHub Actions.** That is the only supported
   verification loop: you push, you watch, you read the logs, you fix.

Allowed locally: reading/editing code, `rg`/`grep`/`find`, `git`, `gh`, YAML/JSON linting,
and `npm` work inside `admin-ui/` when the task is frontend-only.

## 2. The CI loop (use this for every change)

The check workflow is [`.github/workflows/openhands-dev.yml`](.github/workflows/openhands-dev.yml).
It runs `cargo check --workspace --all-targets` on `ubuntu-latest` (4 vCPU / 16 GB RAM) and
triggers on pushes to branches matching `openhands/**` or `dev/**` (plus manual dispatch).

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

**Iteration etiquette**

- Fix one cause per push. Cold-cache compiles are expensive; batching unrelated guesses
  wastes 10+ minutes per attempt and muddies the signal.
- Keep pushing to the same branch — never open a new branch or PR per attempt.
- If a run is queued/running and you already know the fix, just push; `concurrency` cancels
  the superseded run automatically.
- Never conclude "it works" without a green run. Local reasoning is not verification.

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
- `CARGO_INCREMENTAL=0` keeps `target/` small in CI; incremental compilation only helps
  repeated local compiles, which we never do.
- `CARGO_TERM_COLOR=never` keeps logs plain so failures are easy to read and grep.
- Default features only. Do **not** add `--all-features` (pulls `cuda`, which no runner has)
  and do not add `--release` to this workflow.
- Timings on `ubuntu-latest`: cold `cargo check --workspace --all-targets` ≈ 13 minutes;
  warm run restoring the ~1.2 GB cache ≈ 4 minutes. The job timeout is 90 minutes.
- System packages the check needs: `cmake` + `perl` (protobuf-src / vendored OpenSSL build
  scripts), `nasm` (`rav1e`, pulled in by `image`'s `avif-encoder`, panics without it),
  `pkg-config`, `libssl-dev`. If a new dependency adds a C/asm build script, add the tool
  to that step rather than disabling features.
- Verified on `openhands/ci-check-workflow`: run `50076873303` cold 13m14s (seeded the
  1.19 GiB cache), run `50079918485` warm 3m54s. Both green.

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
- `admin-ui/` — React 19 + Vite + Tailwind dashboard (`npm install && npm run build`).
- `.github/workflows/build.yml` — release builds on `v*` tags only. Not a debug tool.
- `.github/workflows/openhands-dev.yml` — the check workflow described above.
