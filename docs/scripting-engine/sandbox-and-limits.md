# Sandbox and Limits

What a script can touch, what it cannot, and the budgets that stop it.

## Isolation model

| Shared with the host | Isolated |
| :--- | :--- |
| The OS process, its memory space, its CPU time | The JavaScript runtime, created per invocation |
| The database connection pool (through `$db`) | Global state: each run starts with fresh globals |
| The filesystem (through `$fs`, scope-rooted) | Module scope: no `let` survives between runs |
| The network stack (through the guard) | No threads, no child processes, no IPC |

Scripts are **not** sandboxed against resource exhaustion by the OS. They are
constrained by budgets and by capability removal. That is a deliberate trade:
one process, no container per request, predictable latency — and a hard rule
that anything which could stall the event loop is either absent or throws.

## Capability matrix

| Capability | Root | Tenant / Sandbox | Notes |
| :--- | :--- | :--- | :--- |
| `$db` records, users, collections, query | ✅ | ✅ own scope | Scope-bound at construction |
| `$fs` read/write | ✅ all scopes | ✅ own scope | `..` rejected; scratch then persistent |
| `$files` media store | ✅ | ✅ | Signed URLs |
| `fetch`, `$http` | ✅ any address | ✅ public, plus own port | See [network-policy.md](network-policy.md) |
| `$env.get` secrets | ✅ | ✅ | The only supported secret route |
| `$cache`, `$ai`, `$queue`, `$run`, `$mail`, `$realtime` | ✅ | ✅ | `$run` respects script visibility |
| `$cmd` (spawn processes) | ✅ | ❌ throws | Root only |
| `$root` (tenants, sandboxes, keys) | ✅ | ❌ undefined | Root only |
| `process.env` | static stub | static stub | Never contains host environment |
| `process.exit` | throws | throws | Cannot terminate the process |
| `child_process`, `net`, `tls`, `dns`, `vm`, `worker_threads`, `cluster`, `os`, `zlib`, `stream` | ❌ | ❌ | Blocked imports, explicit error |
| `eval` / `new Function` | ✅ | ✅ | Same runtime, same budgets |

## Budgets

| Budget | Default | Variable | On breach |
| :--- | :--- | :--- | :--- |
| CPU time per script | 1000 ms | `SCRIPT_MAX_CPU_MS` | Interrupted at a 10 ms slice boundary |
| Wall clock per script | 60 s | `SCRIPT_EXECUTION_TIMEOUT` | `Script timed out after <n> seconds.` |
| Concurrent scripts per scope | 50 | `SCOPE_EXECUTION_LIMIT` | `Execution limit reached for scope …` |
| Concurrent HTTP requests per scope | 5 | `SCOPE_HTTP_LIMIT` | `exceeded concurrent fetch limits` |
| HTTP request timeout | 15 000 ms | per call (`fetch(url, { timeout })`) | Request aborted, clamped to 1–300 000 ms |

CPU is measured, not assumed. The scheduler charges a task only while it runs
JavaScript; a script parked in `fetch`, `$util.sleep`, or a database call does
not consume its budget. That is why an invocation can legitimately run for
longer than `SCRIPT_MAX_CPU_MS` of wall time, and why a tight loop is stopped in
about a second.

Memory: there is **no** per-script heap cap. A script that allocates without
bound is stopped by the CPU budget or the wall clock, and the process memory
limit applies to everyone. Do not write scripts that buffer unbounded upstream
responses.

## Filesystem isolation

`$fs` and `node:fs` share one resolver, so the rules are identical everywhere:

- The scope decides the root. A tenant script cannot name another tenant's path.
- `..` anywhere in a path is rejected with `Path traversal forbidden`, before
  any filesystem call.
- Writes land in the scope's scratch area. Reads check scratch first, then
  persistent storage. That is why a file written by one invocation is visible to
  the next, but a *temp* file is not guaranteed to survive a restart.
- Root scripts address other scopes explicitly: `tenant:<id>/path`,
  `sandbox:<id>/path`.

## Secrets

Secrets are available only through `$env.get(key)`. The `process` object
deliberately carries no host environment, so:

- `JSON.stringify(process.env)` cannot leak configuration.
- A dependency that logs `process.env` logs two constants.
- `$env.list()` returns key names, not values.

Scripts cannot read the server's environment, its config files, its TLS keys, or
the vault directly. `$env` is the boundary, and it is the only one.

## What a script cannot do

- Start processes, threads, or workers.
- Open raw sockets, DNS lookups, or TLS connections (`fetch` is the only door).
- Reach metadata endpoints, private ranges, or internal hostnames.
- Exit the process or install signal handlers.
- Read or write outside its scope.
- Read another tenant's data by changing a database name — the handle is already
  bound to the scope.
- Outlive its invocation: pending timers and promises are discarded when the
  handler settles.
- Persist state between invocations, except through `$cache`, the database, or
  the filesystem.

## Hardening checklist for script authors

1. Validate `req.json()` before using it; nothing type-checks at runtime.
2. Never build a URL from untrusted input without an allowlist — the SSRF guard
   stops internal addresses, not your own `?redirect=` parameter.
3. Wrap upstream calls in a `timeout` and handle non-2xx explicitly.
4. Use `$env.get` for credentials and never log them.
5. Prefer `fs.promises`/`$fs` over the throwing `…Sync` stubs; prefer
   `node:stream/web` over the global `ReadableStream` shim.
6. Keep CPU work under the budget: 1000 ms is generous for I/O orchestration and
   tight for computation. Move heavy work into a queue job.
7. Return a `Response` with an explicit status when the outcome matters to the
   caller; a thrown error becomes a 500.

## Verifying the sandbox

The behaviour described here is covered by:

- `crates/apexkit-core/src/scripting/builtins/http.rs::net_policy_tests` — nine
  unit tests on address classification.
- [`apexkit_tools/test/pysuite/test_scripting_sandbox.py`](../../apexkit_tools/test/pysuite/test_scripting_sandbox.py) —
  end-to-end: virtual modules, blocked modules, blocked schemes, BOM handling,
  filesystem shim semantics, frozen `process`.
- `crates/apexkit-core/src/scripting/engine.rs` prelude tests for timer and
  `Response` behaviour.

All Rust and Python verification runs in CI
(`.github/workflows/openhands-dev.yml`); the engine is never compiled locally.
