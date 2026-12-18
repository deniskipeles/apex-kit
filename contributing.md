# Contributing to ApexKit 🚀

Welcome to the ApexKit project! We are thrilled that you want to contribute. ApexKit is a modern, Rust-powered Backend-as-a-Service (BaaS) and AI-Architect platform featuring multi-tenancy, built-in vector search, server-side JS scripting, and edge replication.

This document serves as the single source of truth for setting up your environment, understanding the architecture, and submitting high-quality contributions.

## Table of Contents
1. [Architecture Overview](#1-architecture-overview)
2. [Prerequisites](#2-prerequisites)
3. [Local Development Setup](#3-local-development-setup)
4. [Branching & Versioning Strategy](#4-branching--versioning-strategy)
5. [Database & Migrations (UUID v7)](#5-database--migrations-uuid-v7)
6. [Coding Guidelines](#6-coding-guidelines)
7. [Testing](#7-testing)
8. [Submitting a Pull Request](#8-submitting-a-pull-request)

---

## 1. Architecture Overview

ApexKit is structured as a Cargo Workspace Monorepo:

*   **`apexkit-api/`**: The Axum web server, routing, gRPC/WebSocket replication layer, and HTTP endpoints.
*   **`apexkit-core/`**: The core logic. Contains the database traits (Rusqlite), Server-side JS engine (Boa), Tantivy search engine, caching (Moka), and security/cryptography.
*   **`apex-vector/`**: The AI embedding generation (Candle) and in-memory vector indexing (HNSW) module.
*   **`admin-ui/`**: The React/Vite/TypeScript frontend dashboard.

**Key Technologies:**
*   **Backend**: Rust, Axum, Tonic (gRPC), Rusqlite (SQLite WAL mode), Boa (JavaScript engine).
*   **Frontend**: React 19, Zustand, Tailwind CSS, Monaco Editor.

---

## 2. Prerequisites

Before you begin, ensure you have the following installed on your system:

*   **Rust**: Latest stable version (`rustup update`).
*   **Node.js**: v18.0.0 or higher.
*   **Package Manager**: `npm` (or `pnpm`).
*   **C Compiler**: `build-essential` (Linux) or Xcode Command Line Tools (macOS) for compiling SQLite and Candle dependencies.
*   **Protobuf Compiler**: While the project uses `protobuf-src` to compile locally, having `protoc` installed in your system PATH is highly recommended.

> **Heads-up on memory:** the workspace pulls in ONNX Runtime, Candle, Wasmtime, bundled SQLite and OpenSSL, plus a `protoc` built from source. A cold debug build wants roughly 16 GB of RAM and several GB of disk. On a smaller machine the compiler gets `SIGKILL`ed (`signal: 9`) or the disk fills up. That is expected, not a bug in your change: push a branch and let CI build it (§7).

---

## 3. Local Development Setup

### Step 1: Clone the Repository
```bash
git clone https://github.com/your-org/apexkit.git
cd apexkit
```

### Step 2: Environment Variables
Create a `.env` file in the root directory:
```env
APEXKIT_MASTER_KEY="<generate-a-32-byte-base64-string>"
APEXKIT_VECTOR_TEXT_MODEL="gemma-300m"   # optional, selects the embedding model
HF_TOKEN="your_huggingface_token"        # optional, for downloading models
PORT=5000                                # optional, the server default
```
*(If you do not provide a master key, the server generates one on first boot, prints it, and
asks you to put it in `.env`. The key encrypts the vault, so losing it loses the data it
protects. `APEXKIT_VECTOR_TEXT_MODEL` accepts the families listed in
`crates/apexkit-vector/src/embedder.rs`; unknown values fall back to the default.)*

### Step 3: Build the Admin UI
ApexKit serves its dashboard directly from the Rust binary. You must build the UI first so the Rust `rust-embed` macro can bundle it.

```bash
cd admin-ui
npm install
npm run build
cd ..
```
*(For frontend-only development, you can run `npm run dev` in the `admin-ui` folder while the Rust backend runs on port 5000).*

### Step 4: Run the Backend
Run the server in development mode. `apexkit-cli` is the workspace's only binary (the release
workflow renames it to `apexkit`):
```bash
cargo run -p apexkit-cli -- --port 5000
```
The API will be available at `http://localhost:5000`, and the admin dashboard at `http://localhost:5000/_dashboard`.

---

## 4. Branching & Versioning Strategy

ApexKit recently underwent a major migration from Auto-Incrementing Integers to **UUID v7** for database primary keys. 

*   **`main` branch**: The bleeding-edge branch. All new development, features, and UUID v7 implementations happen here. (Version `0.2.x+`).
*   **`v0.1-legacy` branch**: The older Integer-based version of ApexKit. We only accept **critical security patches and bug fixes** to this branch. No new features.

### Creating a Branch
Always branch off `main` for new features:
```bash
git checkout main
git pull origin main
git checkout -b feature/your-feature-name
# or
git checkout -b fix/your-bug-fix
```

---

## 5. Database & Migrations (UUID v7)

Because ApexKit uses local SQLite files rather than a centralized DB server, migrations are handled **in code at application startup**.

### Working with IDs
As of v0.2.0, **all database IDs are `String` types containing UUID v7s**. 
*   Do NOT use `conn.last_insert_rowid()`.
*   Always generate IDs in the application layer and pass them to SQL:
    ```rust
    let new_id = uuid::Uuid::now_v7().to_string();
    ```

### Adding Schema Changes
If you need to change the internal SQLite tables (e.g., adding a column to `_users` or `_tenants`), you must add a migration block in **`apexkit-core/src/migrations.rs`**.

1. Increment the target `user_version` check.
2. Write raw SQL `ALTER TABLE` or `CREATE TABLE` commands.
3. Update the `setup_*` initialization functions in `apexkit-core/src/lib.rs` for *new* users.

---

## 6. Coding Guidelines

### Rust (Backend)
1. **Formatting**: Always format your code before committing. CI runs `cargo fmt --all -- --check` as its first stage, so unformatted code fails before it ever compiles.
   ```bash
   cargo fmt --all
   ```
   If you cannot build the workspace locally, format through CI instead: the
   [`cargo-fmt-patch.yml`](.github/workflows/cargo-fmt-patch.yml) workflow runs `rustfmt` on a
   pushed branch and hands back a patch to apply. See §4 of [`AGENTS.md`](AGENTS.md).
2. **Linting**: Keep the code clean of warnings.
   ```bash
   cargo clippy -- -D warnings
   ```
3. **Error Handling**: Use the internal `AppError` enum for API routes. Do not `.unwrap()` or `panic!()` in production paths; use `?` and bubble errors up gracefully.
4. **Async Blocking**: If you are calling heavy CPU operations (like Candle ML generation or heavy file I/O), wrap it in `tokio::task::spawn_blocking` to prevent starving the async runtime.

### React (Frontend)
1. **Component Structure**: Place generic UI elements in `components/ui/` and feature-specific components in `features/<name>/components/`.
2. **State Management**: Use `Zustand` for global state. Do not overuse React Context unless absolutely necessary.
3. **Styling**: Use Tailwind CSS. Stick to CSS variables for colors (e.g., `bg-background`, `text-primary`) to maintain Dark/Light mode compatibility.

---

## 7. Testing

Everything that compiles or executes Rust runs in GitHub Actions, through
[`.github/workflows/openhands-dev.yml`](.github/workflows/openhands-dev.yml). It triggers on
pushes to `openhands/**` and `dev/**`, or on a manual dispatch.

| Stage | Command | What it proves |
| :--- | :--- | :--- |
| Formatting | `cargo fmt --all -- --check` | style gate; runs first, fails fast |
| Compile | `cargo check --workspace --all-targets` | every crate and test target type-checks |
| Rust tests | `cargo test --workspace --no-fail-fast` | unit + integration tests (~307 today) |
| Python suite | `pytest -q` | 127 end-to-end tests against a debug build of `apexkit-cli` |

Every stage is a hard gate: a red stage stops the ones after it, and the Python suite only
starts once the whole Rust suite is green. `--no-fail-fast` still lists every failing test
binary in one run, so one iteration shows you the complete failure set.

### Running a subset while debugging

Push your branch, then narrow the run from the Actions tab or by temporarily editing the
workflow:

```yaml
# Rust: a single test or module
run: cargo test -p apexkit-core --test search_test -- --nocapture

# Python: a single file
run: pytest -q test_system_routes.py
```

Revert the narrowing before you open the pull request.

### Writing tests that match production

- Integration tests in `crates/apexkit-api/tests/` drive the router in-process. Middleware
  behaviour (CORS, rate limiting, compression) lives in `production_router`, not in the bare
  `app_router`, so use the `fresh_app_production` and `send_req` helpers in
  `tests/common/mod.rs` when you assert on those layers. `send_req` injects the loopback
  `ConnectInfo` that socket-bound servers provide; without it handlers return 500.
- Prefer behavioural assertions. Execute the generated SQL or drive the HTTP endpoint and
  check the result, rather than matching a string that a refactor can change.
- A failing test is a bug report until proven otherwise. Check the production code before you
  touch the assertion.

---

## 8. Submitting a Pull Request

When you are ready to share your code:

1. **Commit your changes** using conventional commit messages:
   * `feat: added custom model support`
   * `fix: resolved gRPC disconnection panic`
   * `docs: updated API swagger documentation`
2. **Push your branch** to your fork.
3. **Open a Pull Request** against the `main` branch.
4. **PR Checklist**:
   * [ ] `cargo fmt --all -- --check` passes (locally, or via the fmt-patch workflow).
   * [ ] The GitHub Actions run for my branch is green: formatting, `cargo check`, the Rust test suite and the Python suite (§7).
   * [ ] If I changed the frontend, `npm run lint`, `npx tsc --noEmit` and `npm run build` pass in `admin-ui/`, and I copied `admin-ui/dist/*` into `static/dashboard/` if the maintainer workflow expects committed assets.
   * [ ] I have updated the relevant documentation (`README.md`, `contributing.md`, `docs/usage/`, `docs/sdk/`) and OpenAPI annotations (`utoipa`).
   * [ ] I have not made the suite look green by adding `#[ignore]`, deleting assertions or loosening them silently.

### Review Process
A maintainer will review your PR. If changes are requested, please push them to the same branch. Once approved, the maintainer will squash and merge your contribution!

***

**Thank you for helping make ApexKit better! ⚡️**