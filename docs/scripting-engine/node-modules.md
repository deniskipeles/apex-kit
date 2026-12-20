# Node Modules

Scripts can import a fixed slice of Node. The slice is explicit: an allowlist of
twelve modules, a shim for each, and a hard refusal for everything else. Source:
[`crates/apexkit-core/src/scripting/module_loader.rs`](../../crates/apexkit-core/src/scripting/module_loader.rs).

```typescript
import { readFile } from "node:fs/promises";   // prefixed form
import path from "path";                        // bare form, identical
```

`node:fs` and `fs` resolve to the same module. There is no `package.json`
resolution, no `node_modules`, and no dependency installation: a script can only
import what is listed here, a relative file, a `@/custom/…` or `@/esm/…` module,
or an absolute `https://` URL.

## The allowlist

| Module | Backing | Exports |
| :--- | :--- | :--- |
| `node:buffer` | LLRT | `Buffer` (from, alloc, concat, toString, byteLength, …) |
| `node:crypto` | LLRT | `createHash`, `createHmac`, `randomBytes`, `randomUUID`, `webcrypto`, `timingSafeEqual`, … |
| `node:events` | LLRT | `EventEmitter`, `once`, `on`, `addAbortListener` |
| `node:path` | LLRT | `join`, `resolve`, `dirname`, `basename`, `extname`, `normalize`, `relative`, `sep`, … |
| `node:url` | LLRT | `URL`, `URLSearchParams`, `fileURLToPath`, `pathToFileURL`, `format`, `parse`, `resolve` |
| `node:util` | LLRT | `format`, `inspect`, `promisify`, `callbackify`, `types`, `TextEncoder`, `TextDecoder` |
| `node:stream/web` | LLRT | `ReadableStream`, `WritableStream`, `TransformStream`, `ByteLengthQueuingStrategy`, `CountQueuingStrategy` |
| `node:fs/promises` | ApexKit shim | 14 async functions over `$fs` (below) |
| `node:fs` | ApexKit shim | `promises`, `constants`, throwing `…Sync` stubs |
| `node:process` | ApexKit shim | The frozen `process` object, also available as a global |
| `node:console` | ApexKit shim | `log`, `info`, `warn`, `error` |
| `node:abort` | ApexKit shim | `AbortController`, `AbortSignal` |

## Globals versus module exports

Some globals are installed by the prelude *after* LLRT, so the global and the
module export are not always the same object:

| Name | Global | `import` from the module |
| :--- | :--- | :--- |
| `URL`, `URLSearchParams` | ApexKit prelude | LLRT implementation |
| `ReadableStream` | ApexKit shim (reader reports `done` immediately) | LLRT `ReadableStream`, real streaming |
| `Blob` | ApexKit shim (metadata only) | — |
| `crypto` | ApexKit prelude (`randomUUID`, `getRandomValues`, `subtle`) | LLRT `node:crypto` |
| `AbortController`, `AbortSignal` | LLRT | same objects |

Practical rule: for anything stream-shaped, import from `node:stream/web`
rather than relying on the global.

## `node:fs/promises`

Backed by the scoped `$fs` builtin, so every call inherits scope isolation and
path-traversal rejection.

| Function | Returns |
| :--- | :--- |
| `readFile(path)` | `Uint8Array`/`Buffer` of the file |
| `readFile(path, "utf8")` (or `{ encoding }`) | `string` |
| `writeFile(path, string)` | resolves when written |
| `writeFile(path, ArrayBuffer \| Uint8Array)` | resolves when written |
| `appendFile(path, data)` | resolves; read-modify-write |
| `readdir(path)` | `string[]` of names |
| `readdir(path, { withFileTypes: true })` | `{ name, isFile(), isDirectory() }[]` |
| `mkdir(path)` | resolves; creates parents |
| `rm(path)`, `rmdir(path)`, `unlink(path)` | resolves |
| `stat(path)`, `lstat(path)` | `{ size, isFile(), isDirectory(), mtimeMs, birthtimeMs, mtime }` |
| `access(path)` | resolves, or rejects with `ENOENT` |
| `copyFile(src, dest)` | resolves |
| `rename(from, to)` | resolves; implemented as copy-then-delete |
| `mkdtemp(prefix)` | new directory path |
| `constants` | `{ F_OK, R_OK, W_OK, X_OK }` |

Missing files reject with an error carrying `code` (`ENOENT`), `path`, and
`syscall`, which is what most libraries check.

## `node:fs`

Re-exports `promises` and `constants`, and provides `readFileSync`,
`writeFileSync`, `appendFileSync`, `readdirSync`, `mkdirSync`, `rmSync`,
`unlinkSync`, `statSync`, `existsSync` as functions that **throw** with a
message pointing at the async equivalent. The runtime is single-threaded, so a
blocking call would stall every other script on the worker; rather than silently
stall, the call fails and tells you what to use instead.

```typescript
import fs from "node:fs";

fs.existsSync("a.txt");            // throws: async-only filesystem
await fs.promises.access("a.txt"); // correct
```

## `node:crypto`

LLRT's implementation, so it is real cryptography: `createHash("sha256")`,
`createHmac`, `randomBytes`, `randomUUID`, `timingSafeEqual`, and a `webcrypto`
sub-object exposing `subtle`. Hash digests are returned as `Buffer`s; call
`.toString("hex")` for a hex string.

## `node:path`, `node:url`, `node:util`, `node:buffer`, `node:events`

Pure computations with no host access. `path` is POSIX-only — `win32` helpers
exist in LLRT but are meaningless here. `Buffer` is LLRT's implementation and
interoperates with `Uint8Array`.

## `node:console`

Maps onto the four methods ApexKit implements: `log`, `info`, `warn`, `error`.
Methods Node also has but ApexKit does not (`debug`, `trace`, `table`, `dir`,
`group`, `time`, …) fall back to `log` rather than throwing.

## `node:process`

The same frozen object as `globalThis.process`: static `env`, `nextTick`,
`hrtime`, `version`, `platform`, `argv`, `cwd()`, `stdout`/`stderr`, and an
`exit` that throws. There is no IPC, no signals, no `chdir`, and no real
environment.

## `node:abort`

`AbortController` and `AbortSignal`, identical to the globals.

## Blocked modules

These resolve to an explicit refusal —
`node:<name> is not available inside the ApexKit sandbox` — rather than a
confusing module-not-found:

```
async_hooks  child_process  cluster      dgram       diagnostics_channel
dns          http           http2        https       inspector
module       net            os           perf_hooks  readline
repl         stream         string_decoder            tls
trace_events tty            v8           vm          wasi
worker_threads              zlib
```

Each one either hands out a host handle (sockets, processes, threads, filesystem
metadata, VM contexts) or is impossible to support in a single-threaded runtime.
`os`, `stream`, and `zlib` are blocked rather than shimmed because partial
implementations produce subtle, hard-to-debug failures; the error message is the
feature.

An unknown module name fails with `Unknown builtin module 'node:<name>'`.

## Remote imports

```typescript
import { helper } from "https://cdn.example.com/lib/helper.js";
```

The body is fetched with a 15-second timeout through `guard_remote_url`, which
rejects non-public literal hosts. The module body is cached process-wide with no
expiry. Note the limits: the fetch uses the blocking `ureq` client, which does
its own DNS resolution and follows its own redirects, so the full SSRF guard
described in [network-policy.md](network-policy.md) applies to `fetch` and
`$http` but only partially to remote imports.

## Differences from Node, in one table

| Node behaviour | Here |
| :--- | :--- |
| `fs.readFileSync` works | Throws; use `fs.promises` or `$fs` |
| `process.env.ANYTHING` | Only `NODE_ENV` and `APEXKIT_RUNTIME`; use `$env` |
| `process.exit(0)` exits | Throws |
| `require()` | Not available; use `import` |
| `node_modules` resolution | Not available |
| `setInterval` runs forever | Runs only while the invocation is alive |
| `Buffer` is everywhere | `Buffer` from `node:buffer`; globals return plain `Uint8Array` |
| `stream` pipelines | Blocked; use `node:stream/web` or buffer the whole body |
| `new ReadableStream()` streams | Global is a shim; import from `node:stream/web` |
