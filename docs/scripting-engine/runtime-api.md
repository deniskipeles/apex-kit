# Runtime API

Every global available to a script, verified against
[`crates/apexkit-core/src/scripting/`](../../crates/apexkit-core/src/scripting/).
Anything not listed here does not exist. For Node module imports see
[node-modules.md](node-modules.md).

Availability by scope: **root** scripts see everything; **tenant** and
**sandbox** scripts see everything except `$root` and `$cmd`, whose methods
throw when called outside the root scope.

## Web platform

### `fetch(url, options?)`

```typescript
const res = await fetch("https://api.example.com/items", {
  method: "POST",
  headers: { "content-type": "application/json", authorization: `Bearer ${token}` },
  body: JSON.stringify({ q: "widgets" }),
  redirect: "follow",        // "follow" | "error" | "manual"
  timeout: 10_000,           // ms, default 15 000, clamped to 1–300 000
  signal: AbortSignal.timeout(5_000),
});

if (!res.ok) throw new Error(`upstream ${res.status}`);
const data = await res.json();
```

- Returns a `Response` with `status`, `statusText`, `ok`, `headers`, `url`.
- `body` may be a string, a plain object (sent as JSON), or a byte buffer.
- `signal` is honoured: a pre-aborted signal rejects before the request is
  dispatched, and an abort during flight rejects the promise.
- Subject to the network policy in [network-policy.md](network-policy.md).

### `Request`

| Member | Notes |
| :--- | :--- |
| `url` | Invocation prefix stripped, query preserved |
| `method` | Uppercase |
| `headers` | `Headers` |
| `bodyData`, `args` | Raw parsed body |
| `auth` | `{ id, email, role, scope }` or `null` |
| `json()`, `text()`, `arrayBuffer()`, `clone()` | Async body accessors |

### `Response`

```typescript
new Response(body, { status: 201, headers: { "content-type": "application/json" } })
```

`text()`, `json()`, and `arrayBuffer()` are async. A UTF-8 BOM at the start of
the body is stripped, so `await res.json()` works against origins that emit one.
Byte bodies round-trip: an `ArrayBuffer` or typed array returned from a script
is base64-encoded for transport.

### `Headers`

`get`, `getAll`, `has`, `set`, `append`, `delete`, `entries`, `keys`, `values`,
`forEach`, iteration, `toString`. Lookups are case-insensitive.

### `URL` and `URLSearchParams`

Standard behaviour: `origin`, `pathname`, `search`, `hash`, `searchParams`,
`URLSearchParams` with `append`/`get`/`getAll`/`set`/`delete`/iteration.

### Timers

| Global | Behaviour |
| :--- | :--- |
| `setTimeout(fn, ms)` | Returns an id; the callback runs while the script is alive |
| `clearTimeout(id)` | Cancels a pending timeout |
| `setInterval(fn, ms)` | Repeating; returns an id |
| `clearInterval(id)` | Stops the interval |
| `setImmediate(fn)` | Zero-delay `setTimeout` |
| `queueMicrotask(fn)` | Microtask via the promise queue |

Timers only fire while the invocation is alive. A script that returns
immediately drops its pending timers and intervals — the runtime is discarded
when the handler settles. Use `await $util.sleep(ms)` to keep an invocation
open deliberately.

### `AbortController` / `AbortSignal`

`new AbortController()`, `controller.abort(reason)`, `controller.signal`,
`AbortSignal.timeout(ms)`. Feed the signal to `fetch` for cancellation.

### Encoding and hashing

| Global | Notes |
| :--- | :--- |
| `TextEncoder`, `TextDecoder` | UTF-8 |
| `atob`, `btoa` | Base64 |
| `Blob` | Size and type metadata; used by Hono's response helpers |
| `crypto.randomUUID()`, `crypto.getRandomValues()`, `crypto.subtle.digest/sign/verify/importKey` | WebCrypto subset; HMAC and digest are the supported paths |
| `WebAssembly.compile/instantiate/instantiateStreaming` | Async WASM loading; see `$wasm` for the module-level API |

> `Blob` and the global `ReadableStream` are compatibility shims, not full
> implementations. `new ReadableStream()` yields a reader that reports `done`
> immediately. If you need real streams, import them from `node:stream/web`
> (see [node-modules.md](node-modules.md)).

### `console`

`log`, `info`, `warn`, `error`. Output is captured per script and attributed to
the invocation.

### `process`

A frozen, Node-shaped object with **no host access**:

| Member | Value |
| :--- | :--- |
| `env.NODE_ENV` | `"production"` |
| `env.APEXKIT_RUNTIME` | `"quickjs"` |
| `version`, `versions` | Node 20 / QuickJS / ApexKit version strings |
| `platform`, `arch`, `pid`, `argv`, `cwd()` | Static placeholders (`"linux"`, `"x64"`, `1`, …) |
| `nextTick(fn)` | Microtask |
| `hrtime(prev?)` | `[seconds, nanoseconds]` from wall clock |
| `uptime()`, `memoryUsage()` | Zeros |
| `stdout.write`, `stderr.write` | Forward to `console.log` / `console.error` |
| `exit(code)` | **Throws** — scripts cannot terminate the process |
| `on`, `once`, `off`, `removeListener`, `emit`, `listeners` | No-ops that keep libraries from crashing |

Real environment variables are *not* here. Use `$env` for configuration and
`$env.get()` for secrets, which keeps them out of accidental logs and
`JSON.stringify(process.env)`.

## ApexKit builtins

### `$db` and `$apex`

`$db` is the raw, scope-bound database. `$apex` is a chainable facade over it.

```typescript
// Facade
const orders = $apex.collection("orders");
await orders.list({ limit: 20, offset: 0 });
await orders.get("abc123", { expand: "customer" });
await orders.create({ total: 42 });
await orders.update("abc123", { total: 43 });
await orders.delete("abc123");
await $apex.query({ /* ApexQuery v2 document */ });
await $apex.collections.list();
await $apex.users.get("email@example.com");

// Raw form, same scope
await $db.records.list("orders", { limit: 20 });
await $db.records.get("orders", "abc123", "customer");
await $db.records.create("orders", { total: 42 });
await $db.records.update("orders", "abc123", { total: 43 });
await $db.records.delete("orders", "abc123");
await $db.records.instantSearch("orders", "query");
await $db.records.searchVector("orders", "embedding", vector, 10);
await $db.records.getVector("orders", "abc123");
```

`$apex.tenant(id)` and `$apex.sandbox(id)` switch context and are **root-only**;
they throw `Access Denied: Root scope required for context switching.` otherwise.

Query syntax is documented in [`docs/guides/query-engine.md`](../guides/query-engine.md).

### `$fs`, `$files`, `$zip`

`$fs` is the scoped filesystem; `$files` is the media/file-metadata store;
`$zip` builds and inspects archives.

| Call | Returns |
| :--- | :--- |
| `$fs.read(path)` | `string` |
| `$fs.write(path, text)` | `boolean` |
| `$fs.readBytes(path)` | base64 `string` |
| `$fs.writeBytes(path, base64OrBytes)` | `boolean` |
| `$fs.exists(path)` | `boolean` (never throws) |
| `$fs.list(path)` | `[{ name, isDir, size }]` |
| `$fs.stat(path)` | `{ size, isDir, created, modified }` (epoch seconds) |
| `$fs.mkdir(path)` | `boolean`, creates parents |
| `$fs.delete(path)` | `boolean` |
| `$files.save(name, base64, mime?)` | `{ id, url, filename }` |
| `$files.read(filenameOrId)` | base64 `string` |
| `$files.getSignedUrl(filename, ttlSeconds = 900)` | `string` |
| `$files.delete(filenameOrId)` | `boolean` |
| `$zip.create(path, sourceDir?)` | archive info |
| `$zip.extract(path, targetDir)` | extracted paths |
| `$zip.inspect(path)` | entry listing |

Path rules:

- Paths are relative to the scope: a tenant script writing `notes/a.txt` lands
  in that tenant's area and cannot reach another tenant's.
- Writes go to the scope's scratch area first; reads check scratch, then
  persistent storage.
- `..` is rejected outright with `Path traversal forbidden`.
- Root scripts may address other scopes explicitly with `tenant:<id>/…` or
  `sandbox:<id>/…`.

### `$http`

```typescript
const text = await $http.get("https://api.example.com/ping");
const echoed = await $http.post("https://api.example.com/items", { a: 1 });
const data = JSON.parse(text);   // both return the raw body as a string
```

Deliberately minimal: no custom headers, no redirect control, default 15-second
timeout. The return value is the response body as a string for both methods — an
object passed to `post` is sent as JSON, but nothing is parsed on the way back. Use `fetch` when you need any of those. Both paths share the network
guard and the per-scope HTTP semaphore.

### `$util`

| Call | Returns |
| :--- | :--- |
| `$util.uuid()` | UUID v4 |
| `$util.slugify(text)` | URL slug |
| `$util.hash(data, alg)` | hex digest (`sha256`, `sha1`, …) |
| `$util.hmac(data, key)` | hex HMAC |
| `$util.randomHex(len)` | hex string |
| `$util.sleep(ms)` | promise |
| `$util.textEncode(s)` / `$util.textDecode(buf)` | UTF-8 bytes / string |
| `$util.hexEncode(buf)` / `$util.hexDecode(hex)` | hex conversion |
| `$util.base64Encode(s)` / `$util.base64Decode(s)` | text base64 |
| `$util.base64EncodeBuffer(buf)` / `$util.base64DecodeBuffer(s)` | binary base64 |

### `$env`

| Member | Meaning |
| :--- | :--- |
| `BASE_URL` | Root URL of the installation |
| `APP_URL` | Scope-aware URL: `https://app.example.com`, `…/tenant/<id>`, or a tenant subdomain when `APEXKIT_ROOT_DOMAIN` is configured |
| `LOCAL_BASE_URL` | `http://127.0.0.1:<port>` |
| `LOCAL_APP_URL` | Local URL including the tenant/sandbox prefix |
| `SMTP_BLOCKED` | Whether outbound mail is disabled |
| `get(key)` | Secret or config value as string |
| `has(key)` | `boolean` |
| `list()` | `Record<string, string>` of available keys |

`$env` is the only supported route to secrets. `process.env` is a static stub.

### `$cache`

`$cache.get(key)` → `string | null`, `$cache.set(key, value, ttlSeconds?)`,
`$cache.delete(key)`, `$cache.incr(key, delta = 1)` → integer,
`$cache.listKeys()`. Cache survives between invocations; module scope does not.

### `$ai`

`$ai.embed(text)` → vector, `$ai.meanVector(vectors)` → vector,
`$ai.cosineSimilarity(a, b)` → number. `$ai.embed` calls the configured
embedding provider and is metered.

### `$queue`

```typescript
const { pid } = await $queue.spawn(
  `export default async function () { await $db.records.create("log", { at: Date.now() }); }`,
  { timeoutMs: 60_000, args: { orderId: "abc" } }
);

await $queue.status(pid);   // "queued" | "running" | "completed" | "failed" | "timed_out"
await $queue.result(pid);
```

`spawn` takes the **source text** of a module, not a function value: a closure
would carry references the job cannot resolve in its fresh runtime. Pass data
through `args` instead of capturing it.

Jobs run outside the scope concurrency semaphore, with their own limits:
`QUEUE_JOB_DEFAULT_TIMEOUT_MS` (5 min), `QUEUE_JOB_MAX_TIMEOUT_MS` (20 min),
`QUEUE_WINDOW_SECS` (3600), and `QUEUE_MAX_CPU_SECS_PER_WINDOW` (1200).

### `$run`

`$run.script(name, payload)` invokes another script by name and returns its
result. Non-root scopes can only reach scripts they own or scripts marked
`public`.

### `$mail`

`$mail.send(to, subject, body)`. Subject to `SMTP_BLOCKED` and the SMTP
configuration.

### `$realtime`

`$realtime.send(channel, event, data)`. Channels are prefixed per scope
(`root::…`, `tenant_<id>::…`, `sandbox_<id>::…`), so a tenant cannot broadcast
into another tenant's channel.

### `$cmd` (root only)

`$cmd.run(program, args, options)`, `$cmd.spawn(program, args, options)` →
`{ pid }`, `$cmd.status(pid)`, `$cmd.kill(pid)`,
`$cmd.setLimit(program, limit)`. Throws for every non-root scope.

### `$root` (root only)

Administration: `createTenant`, `updateTenant`, `deleteTenant`, `listTenants`,
`getTenantDiskUsage`; `createSandbox`, `updateSandbox`, `deleteSandbox`,
`getSandboxDiskUsage`; `createKey`, `updateKey`, `deleteKey`, `listKeys`; and
`$root.db` for cross-scope queries. The object is not even defined outside the
root scope — it is set to `null` at registration.

### `$wasm`

Low-level WebAssembly: `$wasm.__instantiate(b64, imports)`, `$wasm.call`,
`$wasm.runWasi`, plus memory helpers. Most scripts should use the standard
`WebAssembly` global instead; `$wasm` exists for WASI modules.
