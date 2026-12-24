# Scripting Engine

ApexKit runs user TypeScript and JavaScript on an embedded QuickJS runtime
(`rquickjs`), one runtime per invocation, with a Node.js compatibility layer
built from LLRT primitives. This directory is the reference for that runtime.

| Page | What it covers |
| :--- | :--- |
| [architecture.md](architecture.md) | Execution lifecycle, scopes, concurrency, CPU budget, module loading, the `export default` contract |
| [runtime-api.md](runtime-api.md) | Every global: `fetch`, `Request`, `Response`, `$db`, `$fs`, `$env`, `$util`, `$cache`, `$ai`, `$queue`, `$cmd`, `$root`, … |
| [node-modules.md](node-modules.md) | The twelve importable Node modules, the blocked list, and where the shims differ from Node |
| [network-policy.md](network-policy.md) | SSRF guard: what a script may reach, the three enforcement layers, allow/deny configuration |
| [sandbox-and-limits.md](sandbox-and-limits.md) | Isolation model, hard limits, secrets handling, security checklist |
| [migration-guide.md](migration-guide.md) | Porting from Node, Cloudflare Workers, or Hono, and the traps to expect |

For the HTTP surface that invokes scripts, see
[`docs/guides/edge-functions.md`](../guides/edge-functions.md). For GraphQL
resolvers, see [`docs/v0_1_0/custom-graphql-resolvers.md`](../v0_1_0/custom-graphql-resolvers.md).

## Mental model

```
POST /api/v1/run/<name>              (or a hook, queue, cron, GraphQL field)
        │
        ▼
  fetch Script row  ──────────────►  transpile TypeScript with oxc
        │                                    │
        │                                    ▼
        │                          write /exec_<uuid>.js into the scope VFS
        ▼                                    │
  new QuickJS AsyncRuntime                   │
        ├─ quantum scheduler (CPU budget)    │
        ├─ LLRT primitives  (DOMException, EventTarget, Buffer, URL, streams, crypto)
        ├─ JS prelude       (fetch, Response, Request, timers, process, $apex, $queue)
        ├─ native builtins  ($db, $fs, $env, $util, $cache, $ai, …)
        ├─ module resolver  (node:*, bare specifiers, VFS, remote URLs)
        └─ import("/exec_<uuid>.js") ──► export default async (req) => Response
                                                 │
                                                 ▼
                                     serialize back to JSON / bytes
```

Four things follow from that picture, and they explain most surprises:

1. **Nothing persists between invocations.** The runtime, its globals, and any
   `let` at module scope are created per request and dropped afterwards. Use
   `$cache` for data that must survive.
2. **Every global is installed before your module is imported**, so top-level
   code can call `$db` immediately.
3. **The engine is not Node.** It implements the web platform plus a deliberate
   slice of Node. The slice is enumerated in
   [node-modules.md](node-modules.md); anything outside it fails loudly rather
   than silently behaving differently.
4. **Host access is opt-in per capability.** Filesystem calls are scoped to the
   calling tenant or sandbox, network calls pass through the SSRF guard, and
   `$cmd` / `$root` exist only in the root scope.

## A script in full

```typescript
import { readFile } from "node:fs/promises";

export default async function (req: Request) {
  const { id } = await req.json();
  const record = await $db.records.get("orders", id);

  if (!record) {
    return new Response({ error: "not found" }, { status: 404 });
  }

  const manifest = JSON.parse(await readFile(`orders/${id}.json`, "utf8"));

  return new Response({
    order: record,
    manifest,
    caller: req.auth?.email ?? null,
  });
}
```

Call it with `POST /api/v1/run/<name>` and a JSON body: `req.json()` returns
that body, `req.auth` carries the verified caller, and the returned `Response`
becomes the HTTP response.

## Requirements

- `export default` is mandatory. A script without one fails with
  `No 'export default' found in script`.
- TypeScript is transpiled per request, so type annotations cost nothing — but
  nothing type-checks them. A wrong type is a runtime bug, not a build error.
- The default export receives a `Request` and should return a `Response`, a
  plain object, or nothing. [architecture.md](architecture.md#the-invocation-contract)
  documents how each is serialized.
