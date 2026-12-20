# Edge Functions (Server-Side Logic)

Edge Functions allow you to run custom JavaScript or TypeScript directly on the ApexKit server. They run on an embedded **QuickJS** engine with a Node.js compatibility layer, one sandboxed runtime per invocation.

For the full reference — execution lifecycle, every global, the importable Node modules, the network guard, and the hard limits — see [`docs/scripting-engine/`](../scripting-engine/README.md).

## Triggers

Scripts can be triggered in several ways:
1. **HTTP**: Expose a public or private URL endpoint.
2. **Database Hooks**: Run before or after record creation, update, or deletion.
3. **Cron Jobs**: Run at scheduled intervals (e.g., every hour).
4. **GraphQL**: Act as custom resolvers.

## Global Objects

Inside a script, you have access to powerful global objects:

| Object | Purpose |
| :--- | :--- |
| **`$db`** | Perform database operations (`list`, `create`, `update`, `delete`). |
| **`$http`** | Make external API calls (e.g., to Stripe or Slack). |
| **`$util`** | Utility functions for UUIDs, hashing, and formatting. |
| **`$ai`** | Access AI models for embeddings or generation. |
| **`$cache`** | High-speed, ephemeral Key-Value store. |
| **`$fs`** | Interact with the file storage system. |

## Node.js Modules

Scripts are ES modules, so `import` works the way it does in Node. The modules
below are provided by the sandbox; nothing here touches the host machine.

| Import | What you get |
| :--- | :--- |
| `node:path`, `node:url`, `node:util`, `node:events` | the usual helpers |
| `node:buffer` | `Buffer`, `atob`, `btoa` |
| `node:crypto` | `createHash`, `createHmac`, `randomBytes`, `randomUUID`, `webcrypto` |
| `node:stream/web` | `ReadableStream`, `WritableStream`, `TransformStream` |
| `node:process` | a frozen shim: `env.NODE_ENV`, `nextTick`, `hrtime`, `version` |
| `node:fs` / `node:fs/promises` | the sandboxed file API, async only |

`node:` is optional (`import path from "path"` is the same thing). The host
modules are refused with a clear error instead of a bare module-not-found:
`child_process`, `net`, `http`, `http2`, `dgram`, `dns`, `vm`, `worker_threads`,
`cluster`, `tls`, `inspector` and friends.

```javascript
import { readFile, writeFile } from "node:fs/promises";
import path from "node:path";

export default async function(req) {
  const file = path.join("reports", "latest.txt");
  await writeFile(file, "generated " + new Date().toISOString());
  return new Response({ file, body: await readFile(file, "utf8") });
}
```

`fs` is async only: the `…Sync` calls throw with a message pointing at the
promise API, because a blocked thread would stall the whole server.

## Network Policy

`fetch` and `$http` refuse reserved address space. Root scripts may call
anything; tenant and sandbox scripts may only call public addresses plus the
ApexKit port they are running on.

Blocked: loopback (`127.0.0.0/8`, `::1`), private LANs (`10/8`, `172.16/12`,
`192.168/16`), link-local and cloud metadata (`169.254.169.254`), CGNAT
(`100.64/10`), IPv6 ULA and link-local, and `localhost`/`.local`/`.lan`/
`.internal` names. The check runs before the request, again on the DNS answer,
and again on every redirect, so a public host cannot bounce you into the
metadata endpoint.

Two environment variables tune the policy for the whole instance:

| Variable | Effect |
| :--- | :--- |
| `APEXKIT_NET_DENY` | matching hosts are always refused, root scripts included. |
| `APEXKIT_NET_ALLOW` | when set and non-empty, it is a whitelist: only matching hosts are reachable, public or private. Leave it unset to allow public traffic. |

Both take comma-separated host suffixes (`example.com` also matches
`api.example.com`, `*.example.com` is accepted). Deny wins over allow.

## Example: Stripe Webhook Handler

```javascript
// Trigger: HTTP POST /run/stripe-webhook
export default async function(req) {
    const body = await req.json();

    if (body.type === 'checkout.session.completed') {
        const customerId = body.data.object.customer;

        // Update user status in DB
        await $db.records.update('users', { stripe_id: customerId }, {
            is_premium: true
        });
    }

    return new Response({ received: true });
}
```

## Example: Database Hook (Auto-Slugify)

```javascript
// Trigger: Before Create (Collection: posts)
export default async function(req) {
    const data = req.data;
    data.slug = $util.slugify(data.title);
    return data;
}
```

## Example: AI-Powered Image Tagging

```javascript
// Trigger: After Create (Collection: images)
export default async function(req) {
    const file = req.record.file_path;

    // Get AI generated labels
    const labels = await $ai.analyzeImage(file);

    await $db.records.update('images', req.record.id, {
        tags: labels
    });
}
```

## Sandbox Safety
Edge Functions run in a **completely isolated sandbox**. They cannot:
- Access the host filesystem directly.
- Execute arbitrary system commands (unless specifically enabled via `$cmd` for Root scripts).
- Access memory of other scripts or the main Rust process.
- Reach private networks or cloud metadata endpoints (see Network Policy).

## Performance
Because scripts run in-process using QuickJS, there is **zero cold start time**. Requests are handled with sub-millisecond overhead compared to native code.
