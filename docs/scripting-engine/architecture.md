# Architecture

How a script gets from an HTTP request to a response, and the limits applied
along the way.

## Execution lifecycle

`ScriptEngine::run_script` in
[`crates/apexkit-core/src/scripting/engine.rs`](../../crates/apexkit-core/src/scripting/engine.rs)
performs the same sequence for every invocation.

1. **Resolve the scope.** The calling context yields a scope string —
   `root`, `tenant:<id>`, `sandbox:<id>` — which keys every scoped resource for
   the rest of the run.
2. **Acquire a concurrency permit.** Each scope owns a semaphore of
   `SCOPE_EXECUTION_LIMIT` (default 50) slots. A script waits up to 20 seconds
   for a slot, then fails with
   `Execution limit reached for scope '<scope>'. Too many concurrent scripts running.`
   Background queue jobs skip this step entirely.
3. **Strip the GraphQL metadata.** An `export const graphql = { … }` block is
   removed before execution; it is read by the GraphQL layer, not by the script.
4. **Transpile TypeScript.** `transpile_ts` runs oxc's TypeScript compiler over
   the source, always parsed as **TSX**, so `.tsx` syntax works in any script.
   Syntax errors surface as `TypeScript Transpilation Error: …`.
5. **Stage the module.** The result is written to the scope's virtual filesystem
   as `/exec_<uuid>.js`.
6. **Resolve the base URL.** Database config `general.app_url`, then the
   `APP_URL` environment variable, then `http://127.0.0.1:<port>`. This is what
   `$env.BASE_URL` and `$env.APP_URL` are derived from.
7. **Register the CPU budget.** A task is created on the global quantum
   scheduler with `SCRIPT_MAX_CPU_MS` (default 1000 ms) and a 10 ms slice.
8. **Build the runtime.** A fresh `AsyncRuntime` is created per invocation. The
   module loader is installed with the scope's VFS, database, and scope string;
   an interrupt handler wired to the scheduler lets the engine preempt a busy
   script between slices.
9. **Install the world.** `setup_quickjs` initialises the LLRT primitives, then
   evaluates the JavaScript prelude, then registers the native builtins. See
   the order below.
10. **Import and call.** `import("/exec_<uuid>.js")` loads the module; its
    `default` export is called with a `Request`. Errors carry both message and
    JS stack.
11. **Serialize the result.** ApexKit recognises `Response`-shaped values and
    everything else is converted to JSON.
12. **Tear down.** `run_gc()` runs, the runtime idles, the staged module file is
    deleted, and the permit is released.

The whole task is wrapped in `tokio::time::timeout` with
`SCRIPT_EXECUTION_TIMEOUT` (default 60 s), producing
`Script timed out after <n> seconds.`

## Installation order

Order matters, and it is fixed:

```
llrt_exceptions      →  DOMException
llrt_events          →  EventTarget, EventEmitter (depends on DOMException)
llrt_buffer          →  Buffer
llrt_util            →  util primitives
llrt_url             →  URL internals
llrt_stream_web      →  ReadableStream, WritableStream, TransformStream
llrt_crypto          →  crypto primitives
llrt_abort           →  AbortController, AbortSignal
JS prelude           →  fetch, Request, Response, Headers, URL, URLSearchParams,
                        TextEncoder/TextDecoder, Blob, timers, process, console,
                        crypto, WebAssembly, $apex, $queue
native builtins      →  $db, $fs, $files, $zip, $http, $util, $env, $cache, $ai,
                        $cmd, $queue (native), $run, $root, $mail, $realtime, $wasm
```

The prelude deliberately re-declares some globals that LLRT already installed —
`URL`, `ReadableStream`, `Blob`, `crypto`. ApexKit's versions win for the
**globals**; `import … from "node:url"` and `"node:stream/web"` still receive
LLRT's implementations. This asymmetry is documented in
[node-modules.md](node-modules.md#globals-versus-module-exports).

## The invocation contract

The default export receives a `Request`:

```typescript
export default async function (req: Request) { /* … */ }
```

`req` carries:

| Member | Meaning |
| :--- | :--- |
| `req.url` | Request URL with the `/api/v1/(run\|webhook)/<name>` prefix stripped, query and hash preserved |
| `req.method` | Uppercased HTTP method |
| `req.headers` | `Headers` instance (case-insensitive `get`, `has`, iteration) |
| `req.bodyData` / `req.args` | Parsed body exactly as the caller sent it |
| `req.auth` | `{ id, email, role, scope }` decoded from the verified Bearer token, or `null` |
| `await req.json()` | Body as JSON (`{}` when empty, `{}` when unparsable) |
| `await req.text()` | Body as text; non-string bodies are JSON-stringified |
| `await req.arrayBuffer()` | UTF-8 bytes of `text()` |
| `req.clone()` | Copy of the request |

Hooks (before/after create, update, delete) receive the same shape, with the
record or payload in the body.

## Returning a value

| Returned | Response |
| :--- | :--- |
| `new Response(body, { status, headers })` | Used directly, including binary bodies |
| Plain object / array | `200` with JSON body |
| `undefined` / `null` | `200` with `null` body |
| Thrown error | `500` with message and JS stack |

Internally a `Response` becomes
`{ __is_apex_response: true, status, headers, is_binary, b64, body }`. `ArrayBuffer`
and typed-array bodies are base64-encoded into `b64` with `is_binary: true`; a
string body that parses as JSON is sent as JSON.

## Scopes

| Scope | Created for | What it changes |
| :--- | :--- | :--- |
| `root` | Admin/server-level scripts | Full filesystem view, `$root` available, `$cmd` available, may address other scopes with `tenant:<id>/…` and `sandbox:<id>/…` |
| `tenant:<id>` | Tenant-scoped requests | Filesystem rooted at the tenant's directory, `$db` bound to the tenant, `$root` and `$cmd` unavailable |
| `sandbox:<id>` | Sandbox (session) scripts | Filesystem rooted at the sandbox directory, otherwise like a tenant |

Scopes are enforced independently at each boundary — filesystem resolution,
database selection, `$env.APP_URL`, the network guard, and `$cmd` — so a script
cannot escape by going through a different global.

## Module resolution

`ApexModuleResolver::resolve` handles a specifier in this order:

1. `http://` / `https://` → used verbatim, body fetched by the loader (subject
   to the network guard).
2. `node:<name>` → virtual builtin, or a hard refusal for a blocked builtin.
3. Bare name matching a virtual builtin → `apex-builtin:<name>`.
4. Base is remote → resolved as a URL relative to the importing module.
5. `@/custom/<name>` → `./modules/custom/<name>.js`.
6. `@/esm/<name>` → `./modules/esm/<name>.js`.
7. `./` or `../` → joined onto the importing module's path.
8. Anything else → treated as a VFS path.

Remote module bodies are cached in a process-global map with no expiry, so a
remote import is fetched once per process, not once per invocation.

## Concurrency and budgets

| Control | Default | Environment variable |
| :--- | :--- | :--- |
| Concurrent scripts per scope | 50 | `SCOPE_EXECUTION_LIMIT` |
| Wait for a script slot | 20 s | — |
| CPU per script | 1000 ms, preempted every 10 ms | `SCRIPT_MAX_CPU_MS` |
| Wall clock per script | 60 s | `SCRIPT_EXECUTION_TIMEOUT` |
| Concurrent HTTP requests per scope | 5 | `SCOPE_HTTP_LIMIT` |
| Wait for an HTTP slot | 30 s | — |
| Per-request HTTP timeout | 15 000 ms, clamped to 1–300 000 | per call (`fetch(url, { timeout })`) |

The CPU budget is enforced by a round-robin scheduler, not by wall clock: a
script that computes for 1000 ms is stopped even if its 60-second wall clock has
not expired, and a script parked on I/O does not burn its budget. `fetch` and
`$http` call `pause_for_io` around the request for exactly that reason.

## TypeScript and JSX

Every script is compiled as TSX. That means:

- Type annotations, `interface`, `enum`, generics, and `satisfies` are erased.
- JSX compiles to function calls, which is what makes Hono-style handlers work.
- There is **no** type checking. A type error is a runtime error.

## Errors

Failures surface with the originating step so you can tell an import problem
from a runtime problem:

| Prefix | Cause |
| :--- | :--- |
| `TypeScript Transpilation Error:` | oxc rejected the source |
| `Script Import Error:` | module resolution or top-level evaluation failed |
| `Script Evaluation Error:` | the module's promise rejected during load |
| `Script timed out after <n> seconds.` | wall clock exceeded |
| `Hook timed out after <n> seconds.` | same, on the hook path |
| `Execution limit reached for scope …` | scope concurrency exhausted |
| `<Error>: <message>` plus stack | thrown inside the handler |
