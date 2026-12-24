# `@apexkit/sdk`

The official JavaScript/TypeScript client for ApexKit. It wraps the REST API, the GraphQL
endpoint and both real-time transports (`WebSocket` and `SSE`) behind one typed client, and
keeps the JWT plus any custom headers attached to every request.

- Package: `@apexkit/sdk` (source lives at `apexkit_tools/packages/apexkit-js-sdk`)
- Runtime: any environment with `fetch`, `URL` and `FormData` — modern browsers and Node 18+
- Ships ESM (`dist/index.js`), CJS (`dist/index.cjs`) and types (`dist/index.d.ts`)

## Install

```bash
npm install @apexkit/sdk
```

## Quick start

```ts
import { ApexKit } from '@apexkit/sdk';

const apex = new ApexKit('http://127.0.0.1:5000');

await apex.auth.login('admin@example.com', 'secret');      // stores the JWT on the client
const posts = await apex.collection('posts').list({ page: 1, per_page: 20 });
const created = await apex.collection('posts').create({ title: 'Hello' });
```

## Pages

| Page | Covers |
| --- | --- |
| [auth.md](auth.md) | login, registration, OAuth, profile, password reset, roles |
| [collections.md](collections.md) | records CRUD, pagination, full-text and vector search, relations, query engine |
| [files.md](files.md) | uploads (single and resumable), URLs, OpenGraph images, orphan handling |
| [scripts.md](scripts.md) | server-side scripts, the `webhook()` HTTP bridge, UI templates |
| [ai.md](ai.md) | AI actions with token streaming, Architect sessions, plugins, code editing |
| [admin-system.md](admin-system.md) | collections/schema, config, settings, users, tenants, sandboxes, API keys, backups, system ops |
| [realtime.md](realtime.md) | `ApexKitRealtimeWSClient` and `ApexKitRealtimeSSEClient` |
| [types.md](types.md) | every exported interface and type |
| [apexkit-browser-library.md](apexkit-browser-library.md) | the CDN `apex.js` client injected into hosted apps (not this npm package) |

## The client object

```ts
new ApexKit(baseUrl: string, scopeType: ScopeType = 'root', scopeId: string = '')
```

`baseUrl` is the server origin (`https://api.example.com`); a trailing slash is stripped. The
`scopeType`/`scopeId` arguments are what `tenant()` and `sandbox()` set for you — pass them
directly only when you build a scoped client by hand.

| Member | Signature | Notes |
| --- | --- | --- |
| `setHeader` | `(key, value) => this` | Custom header on every later request; chainable |
| `setHeaders` | `(headers) => this` | Merge several at once |
| `removeHeader` | `(key) => this` | |
| `clearHeaders` | `() => this` | |
| `getHeaders` | `() => Record<string, string>` | Copy of the custom headers |
| `scope` | getter | `{ type: 'root' \| 'tenant' \| 'sandbox', id }` |
| `tenant` | `(tenantId) => ApexKit` | New client at `{baseUrl}/tenant/{id}`; inherits token and headers |
| `sandbox` | `(uuid) => ApexKit` | New client at `{baseUrl}/sandbox/{uuid}`; inherits token and headers |
| `setToken` | `(token, user?) => void` | Passing `user` also re-derives the scope from `user.scope` |
| `getToken` | `() => string \| null` | |
| `getUser` | `() => User \| null` | Set by `login`, `register`, `getMe`, `updateMeMetadata` |
| `graphql` | `(query, variables?) => Promise<any>` | `POST {baseUrl}/graphql` |
| `collection` | `(id \| name) => { ...16 methods }` | See [collections.md](collections.md) |
| `webhook` | `(name) => { get, post, put, patch, delete, options, head, execute }` | See [scripts.md](scripts.md) |

Namespaces: `auth`, `admins`, `ai`, `scripts`, `templates`, `files`, `logs`, `utils`, `sites`.
`collection()` and `webhook()` are factories, not getters — call them with an id or name.

### URL layout

| Surface | URL built from `baseUrl` |
| --- | --- |
| REST (root) | `{baseUrl}/api/v1/...` |
| REST (tenant) | `{baseUrl}/tenant/{tenantId}/api/v1/...` |
| REST (sandbox) | `{baseUrl}/sandbox/{uuid}/api/v1/...` |
| GraphQL | `{baseUrl}/graphql` (no `/api/v1`) |
| WebSocket | `{ws baseUrl}/ws` (no `/api/v1`) |
| SSE | `{baseUrl}/api/v1/sse` |

## Multi-tenancy and scopes

```ts
const tenant  = apex.tenant('client-alpha');   // everything below runs in that tenant
const sandbox = apex.sandbox('session-uuid');  // isolated dev copy

await tenant.collection('posts').list();
console.log(tenant.scope);                     // { type: 'tenant', id: 'client-alpha' }
```

Both return **new** clients. Logging in on a scoped client updates only that instance, and
logging in on the root client re-derives its own scope from `user.scope` (`root` or
`tenant:<id>` / `sandbox:<id>`).

## Request conventions

- **Query parameters**: any `options` object is flattened onto the query string. `undefined`
  and `null` values are dropped. A `filter` value that is an object is `JSON.stringify`-ed
  for you.
- **Bodies**: plain objects are sent as JSON with `Content-Type: application/json`. `FormData`
  (file uploads) is passed through untouched so the browser sets the boundary.
- **Headers**: `Authorization: Bearer <token>` is added when a token is set, then custom
  headers from `setHeader(s)` are merged (they can override `Authorization`), then any
  per-request headers win.
- **Responses**: `204` resolves to `null`; `text/plain` and `text/html` resolve to a raw
  string; everything else is parsed as JSON.
- **No retries, no timeouts** except the WebSocket search (5 s). Wrap calls in your own
  retry/timeout logic where it matters.

## Errors

Every failure throws `ApexError`:

```ts
import { ApexError } from '@apexkit/sdk';

try {
  await apex.collection('posts').get(999);
} catch (err) {
  if (err instanceof ApexError) {
    console.error(err.status, err.code, err.message, err.details);
  }
}
```

| Field | Type | Meaning |
| --- | --- | --- |
| `message` | `string` | Server message, response text, or `'API Error'` |
| `status` | `number` | HTTP status; `500` when the SDK cannot read one |
| `code` | `string \| undefined` | Server `error` field; `'graphql_error'` for GraphQL failures |
| `details` | `any` | Server `details`, or the GraphQL `errors` array |

Network failures surface as the platform `TypeError` from `fetch` — they are not wrapped.

## Typing collections

`ApexKit` takes two type parameters so record payloads are typed at the call site:

```ts
type Collections = {
  posts: { title: string; body: string; author?: number };
  authors: { name: string };
};
type Expands = { posts: { author: Collections['authors'] } };

const apex = new ApexKit<Collections, Expands>('https://api.example.com');

const post = await apex.collection('posts').create({ title: 'Hi', body: '...' }); // typeof post.data
const withAuthor = await apex.collection('posts').get(1, { expand: 'author' });   // data + expand
```

Both default to `Record<string, any>`, so untyped clients keep working.

## Pagination and filtering

`QueryOptions` is accepted by `collection().list()` and `admins.listUsers()`:

| Option | Type | Notes |
| --- | --- | --- |
| `page` | `number` | 1-based |
| `per_page` | `number` | Page size |
| `sort` | `string` | e.g. `-created` for descending |
| `filter` | `string \| Record<string, any>` | Object form is JSON-encoded |
| `expand` | `string` | Comma-separated relation names |
| `fields` | `string` | Projection, comma-separated |

List endpoints return `ListResult<T>` — `{ items, total, page?, per_page? }`.

## Method index

Every public method in the package. Use it as a checklist; each links to the page that
documents it.

| Area | Methods | Count | Page |
| --- | --- | ---: | --- |
| Client core | `setHeader` `setHeaders` `removeHeader` `clearHeaders` `getHeaders` `scope` `tenant` `sandbox` `setToken` `getToken` `getUser` `graphql` | 12 | this page |
| `auth` | `listRoles` `login` `register` `getMe` `updateMeMetadata` `logout` `loginWithGithub` `loginWithGoogle` `verifyEmail` `resendVerification` `requestPasswordReset` `confirmPasswordReset` | 12 | [auth.md](auth.md) |
| `collection()` | `list` `create` `get` `update` `patch` `delete` `searchRecordsWithOSE` `searchRecordsInstantlyWithOSE` `searchRecordsWithSQLQueryEngine` `searchVectorWithVector` `searchVectorWithText` `searchImageVectorWithImage` `searchImageVectorWithText` `getVector` `addRelation` `removeRelation` | 16 | [collections.md](collections.md) |
| `files` | `list` `upload` `uploadResumable` `delete` `listOrphans` `resolveOrphans` `getFileUrl` `getOpenGraphUrl` | 8 | [files.md](files.md) |
| `scripts` | `list` `create` `delete` `run` `export` `import` | 6 | [scripts.md](scripts.md) |
| `webhook()` | `get` `post` `put` `patch` `delete` `options` `head` `execute` | 8 | [scripts.md](scripts.md) |
| `templates` | `list` `create` `update` `delete` `export` `import` | 6 | [scripts.md](scripts.md) |
| `ai` | `getActions` `createAction` `deleteAction` `run` `getSession` `chat` `applySessionChanges` `listPlugins` `editCode` `exportActions` `importActions` | 11 | [ai.md](ai.md) |
| `admins` | 49 methods across collections, config, users, settings, storage, backups, API keys, system ops, import/export, WASM, tenants, sandboxes | 49 | [admin-system.md](admin-system.md) |
| `logs` | `list` | 1 | [admin-system.md](admin-system.md#logs) |
| `sites` | `deploy` `listFiles` `delete` | 3 | [admin-system.md](admin-system.md#static-site-deployment) |
| `utils` | `stripHtmlTags` | 1 | [admin-system.md](admin-system.md#utils) |
| `ApexKitRealtimeWSClient` | `connect` `disconnect` `subscribe` `unsubscribe` `sendSignal` `search` `onEvent` | 7 | [realtime.md](realtime.md) |
| `ApexKitRealtimeSSEClient` | `connect` `disconnect` `onEvent` | 3 | [realtime.md](realtime.md) |

## Building the package

```bash
cd apexkit_tools/packages/apexkit-js-sdk
npm install
npm run lint     # tsc, no emit
npm run build    # tsup -> dist/index.js, dist/index.cjs, dist/index.d.ts
```

`dist/` is git-ignored. The published tarball contains `dist` only.
