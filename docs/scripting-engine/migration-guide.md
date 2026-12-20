# Migration Guide

Porting an existing script into ApexKit, and the traps that cost the most time.

## From Node.js

| Node idiom | Replace with | Why |
| :--- | :--- | :--- |
| `require("x")` | `import … from "x"` | ESM only |
| `fs.readFileSync` | `await fs.promises.readFile` or `$fs.read` | The runtime is single-threaded; sync I/O would stall every other script |
| `process.env.API_KEY` | `$env.get("API_KEY")` | `process.env` is a two-key stub, by design |
| `process.exit(1)` | `throw new Error(...)` | Exiting would kill the server |
| `http.request` / `net` / `tls` | `fetch` | Raw sockets are blocked |
| `child_process` | `$cmd` in root scripts; otherwise a queue job | Blocked outside root |
| `setInterval` keeping the process alive | `await $util.sleep()` loop, or a queue job | The runtime is discarded when the handler returns |
| `require("stream")` pipelines | Buffer the body with `await res.arrayBuffer()` | `stream` is blocked; `node:stream/web` covers web streams |

```typescript
// Node
const fs = require("fs");
const key = process.env.API_KEY;
const cfg = JSON.parse(fs.readFileSync("config.json", "utf8"));
process.on("uncaughtException", () => process.exit(1));

// ApexKit
import { readFile } from "node:fs/promises";
const key = $env.get("API_KEY");
const cfg = JSON.parse(await readFile("config.json", "utf8"));
// no process handlers; a thrown error is already reported with a stack
```

## From Cloudflare Workers

The web platform surface is close, which makes this the easiest port:

| Workers | ApexKit |
| :--- | :--- |
| `export default { async fetch(req, env, ctx) }` | `export default async function (req)` |
| `env.MY_KV.get()` | `$cache.get()` |
| `env.MY_SECRET` | `$env.get("MY_SECRET")` |
| `ctx.waitUntil(promise)` | `$queue.spawn(async () => { … })` |
| `Durable Objects` | Database + `$cache` |
| `new Response(stream)` | Return a buffered body; streaming responses are not supported |
| `HTMLRewriter` | Not available |
| `crypto.subtle` | Available (`digest`, `sign`, `verify`, `importKey`) |

The handler signature differs: Workers pass a `context` object, ApexKit passes
the `Request` itself and exposes scope-bound globals.

## From Hono

Hono runs, because the prelude supplies what its runtime checks look for:
`Blob`, `ReadableStream`, `crypto.subtle`, `TextEncoder`/`TextDecoder`,
`URL`/`URLSearchParams`, and JSX transpilation (every script is compiled as
TSX).

```typescript
import { Hono } from "@/esm/hono";   // vendored ESM module

const app = new Hono();

app.get("/items", async (c) => c.json({ items: [] }));

export default async function (req: Request) {
  return app.fetch(req);
}
```

Two caveats: Hono's streaming helpers (`stream`, `streamSSE`) rely on a real
`ReadableStream`, which the global is not — import from `node:stream/web` if you
need one — and middleware that depends on `c.executionCtx.waitUntil` should be
rewritten around `$queue.spawn`.

## Pitfall table

| Symptom | Cause | Fix |
| :--- | :--- | :--- |
| `No 'export default' found in script` | Script exports named functions only | Add `export default async function (req) { … }` |
| `fs.existsSync is not available: ApexKit's sandboxed filesystem is async-only` | Sync filesystem call | `await fs.promises.access(path)` or `await $fs.exists(path)` |
| `node:net is not available inside the ApexKit sandbox` | Blocked module | Use `fetch` |
| `SSRF blocked: internal hostname 'localhost'` | Scoped script calling loopback on another port | Call the server's own port, or move the call into a root script |
| `Script timed out after 60 seconds.` | Wall clock, usually an unresolved promise | Add `timeout` to upstream calls; check for a promise that never settles |
| Script stops silently mid-computation | CPU budget (1000 ms) | Move heavy work to `$queue.spawn` |
| `Execution limit reached for scope …` | 50 concurrent scripts in one scope | Queue work; check for a retry loop |
| `await res.json()` throws on a valid JSON body | Body starts with a UTF-8 BOM | Already handled by `Response.text()`/`json()`; if you read `arrayBuffer()` yourself, strip `0xFEFF` |
| Interval callback never fires | Handler returned before the interval ticked | `await $util.sleep(ms)` inside the handler |
| `ReadableStream` yields `done` immediately | Global is a compatibility shim | `import { ReadableStream } from "node:stream/web"` |
| Values lost between requests | Module scope is per invocation | Persist through `$cache`, the database, or `$fs` |
| `Access Denied: Root scope required for context switching.` | `$apex.tenant()` from a tenant script | Use `$root` from a root script |
| Import of `https://…` works once, then serves stale code | Remote module bodies are cached process-wide with no expiry | Vendor the module as `@/esm/…` or `@/custom/…` |

## Porting checklist

1. Replace `require` with `import`, and check every specifier against
   [node-modules.md](node-modules.md).
2. Move every secret to `$env.get`, and delete `process.env` reads.
3. Convert synchronous filesystem calls to `fs.promises` or `$fs`.
4. Replace `waitUntil`-style fire-and-forget work with `$queue.spawn`.
5. Add explicit `timeout` values to upstream calls.
6. Return `new Response(body, { status })` for anything but the happy path.
7. Test the failure paths: a blocked host, a missing file, a bad JSON body.
