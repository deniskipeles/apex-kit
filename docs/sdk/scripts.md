# Scripts, Webhooks & Templates

Server-side scripts are QuickJS functions stored in the database and reachable over HTTP.
ApexKit exposes three faces of them:

- `apex.scripts` — CRUD and export/import for the script records themselves (admin).
- `apex.webhook(name)` — a fluent HTTP client for one deployed script: any verb, any subpath.
- `apex.templates` — CRUD and export/import for the HTML templates scripts render.

For what a script *is* (triggers, the `ctx` object, the API budget) see
[../scripting-engine/README.md](../scripting-engine/README.md).

## Scripts

| Method | Endpoint | Returns |
| --- | --- | --- |
| `list()` | `GET /admin/scripts` | `{ local, shared, root_total, transparency_enabled }` or `Script[]` |
| `create(data)` | `POST /admin/scripts` | `Script` |
| `delete(id)` | `DELETE /admin/scripts/{id}` | raw response |
| `run(name, variables?)` | `ANY /run/{name}` | whatever the script returns |
| `export(format?)` | `GET /admin/export-scripts?format=json\|txt` | `Blob` |
| `import(file)` | `POST /admin/import-scripts` | raw response |

```ts
const scripts = await apex.scripts.list();
// tenant scope: { local: Script[], shared: Script[], root_total, transparency_enabled }
// root scope:   Script[]

await apex.scripts.create({
  name: 'send-receipt',
  trigger_type: 'http',
  code: 'export default async (ctx) => ({ ok: true })',
  active: true,
});

await apex.scripts.delete(scriptId);

const result = await apex.scripts.run('send-receipt', { order_id: 42, __method__: 'POST' });
```

### `run()` and the `__method__` escape hatch

`/run/{name}` accepts every verb, but the SDK can only send a body on non-GET requests. So the
method travels inside the variables object:

| You pass | The SDK sends |
| --- | --- |
| `{ order_id: 42 }` | `POST /api/v1/run/send-receipt` with body `{ order_id: 42 }` |
| `{ order_id: 42, __method__: 'PUT' }` | `PUT` with body `{ order_id: 42 }` |
| `{ q: 'x', __method__: 'GET' }` | `GET /api/v1/run/send-receipt?q=x` |

`__method__` is stripped from the payload before it is sent. `HEAD` behaves like `GET`.

### Export and import

```ts
const blob = await apex.scripts.export('json');     // 'txt' for a human-readable dump
await apex.scripts.import(fileFromInput);           // File instance, multipart
```

`export` bypasses the normal request pipeline (raw `fetch`, JWT only) and returns a `Blob`;
`import` posts a single `file` field.

## The webhook bridge

`apex.webhook(name)` returns a small client bound to `/api/v1/webhook/{name}` — the modern
alias of `/run/{name}`, supporting subpaths so one script can back a small REST surface.

```ts
const hook = apex.webhook('orders');

await hook.post({ order_id: 42 });                       // POST /webhook/orders
await hook.put('/42', { status: 'shipped' });            // PUT  /webhook/orders/42
await hook.patch('/42', { note: 'left at door' });       // PATCH
await hook.get('/42');                                   // GET  /webhook/orders/42   (params from object/2nd arg)
await hook.delete('/42');                                // DELETE
await hook.options();                                    // OPTIONS
await hook.head('/42');                                  // HEAD
await hook.execute('LOCK', '/42', { ttl: 5 });            // any verb
```

Rules the helper applies for you:

| Argument | Result |
| --- | --- |
| `'42'`, `'/42'`, `'/42/'` | `/webhook/{name}/42` (leading slash added, trailing slashes stripped) |
| `''`, `'/'`, `'./'` | `/webhook/{name}` (no subpath) |
| `'/42?expand=author'` | `/webhook/{name}/42?expand=author` (query preserved) |
| non-string first argument | treated as the payload, no subpath |

GET and HEAD serialise the payload as query parameters; every other verb sends it as a JSON
body. Errors, status codes and response parsing are the same as everywhere else — a script can
return `text/plain` or `text/html` and you will receive a string.

## Templates

| Method | Endpoint | Returns |
| --- | --- | --- |
| `list()` | `GET /admin/templates` | `Template[]` |
| `create(data)` | `POST /admin/templates` | `Template` |
| `update(id, data)` | `PUT /admin/templates/{id}` | `Template` |
| `delete(id)` | `DELETE /admin/templates/{id}` | raw response |
| `export(format?)` | `GET /admin/export-templates?format=json\|txt` | `Blob` |
| `import(file)` | `POST /admin/import-templates` | raw response |

```ts
const templates = await apex.templates.list();

await apex.templates.create({
  slug: 'receipt',
  content: '<h1>{{ order.id }}</h1>',
  script_id: 7,
});

await apex.templates.update(templateId, { content: '<h1>Updated</h1>' });
const dump = await apex.templates.export('txt');
```

`update` sends `PUT` (the server also accepts `PATCH` on the same route). Templates are the
inputs to script rendering and to OpenGraph image generation —
see [files.md](files.md#opengraph-images).

## Types

```ts
interface Script {
  id: string;
  name: string;
  trigger_type: string;
  code: string;
  active: boolean;
  target_collection?: string;
}

interface Template {
  id: string;
  slug: string;
  content: string;
  script_id?: string;
}
```
