# `@apexkit/sdk`

The official JavaScript/TypeScript client for **ApexKit** — the single-node Backend-as-a-Service
with a SQLite-backed document store, Tantivy full-text search, vector search, file storage,
server-side scripts, AI actions and real-time streams.

- Typed end to end: every method and response shape ships as TypeScript
- ESM, CJS and `.d.ts` in one package
- Automatic JWT handling plus custom headers (API keys) and scope switching for tenants and
  sandboxes
- Works in modern browsers and Node 18+

Full documentation: [`docs/sdk`](https://github.com/deniskipeles/apex-kit/tree/main/docs/sdk) —
[auth](https://github.com/deniskipeles/apex-kit/blob/main/docs/sdk/auth.md),
[collections](https://github.com/deniskipeles/apex-kit/blob/main/docs/sdk/collections.md),
[files](https://github.com/deniskipeles/apex-kit/blob/main/docs/sdk/files.md),
[scripts](https://github.com/deniskipeles/apex-kit/blob/main/docs/sdk/scripts.md),
[ai](https://github.com/deniskipeles/apex-kit/blob/main/docs/sdk/ai.md),
[realtime](https://github.com/deniskipeles/apex-kit/blob/main/docs/sdk/realtime.md),
[admin & system](https://github.com/deniskipeles/apex-kit/blob/main/docs/sdk/admin-system.md),
[types](https://github.com/deniskipeles/apex-kit/blob/main/docs/sdk/types.md).

## Install

```bash
npm install @apexkit/sdk
```

## Initialize

```typescript
import { ApexKit } from '@apexkit/sdk';

const client = new ApexKit('https://api.yourdomain.com');

const tenant = client.tenant('customer-tenant-id');   // new client, same token
const sandbox = client.sandbox('sandbox-session-id'); // isolated copy
```

| Member | Purpose |
| --- | --- |
| `client.scope` | `{ type, id }` of the current scope |
| `client.tenant(id)` / `client.sandbox(uuid)` | Scoped clients that inherit the token and headers |
| `client.setToken(token, user?)` | Restore a session; pass `user` to restore the scope too |
| `client.setHeader('x-api-key', key)` | API-key auth instead of a JWT |
| `client.graphql(query, variables)` | `POST {baseUrl}/graphql` |

## Authentication

```typescript
const session = await client.auth.login('user@example.com', 'password123');
console.log(session.user.scope);

await client.auth.register('new@example.com', 'password123', { full_name: 'Ada' });
const me = await client.auth.getMe();
await client.auth.updateMeMetadata({ full_name: 'Ada L.' });

await client.auth.verifyEmail(tokenFromEmailLink);
await client.auth.resendVerification('user@example.com');

await client.auth.requestPasswordReset('user@example.com');
await client.auth.confirmPasswordReset(tokenFromEmailLink, 'new-password');

client.auth.loginWithGoogle('/auth/callback');   // browser redirect
client.auth.loginWithGithub('/auth/callback');

client.auth.logout();                            // clears the in-memory token
```

## Records

```typescript
const posts = client.collection('posts');

const page = await posts.list({
  page: 1,
  per_page: 20,
  sort: '-created',
  filter: { status: 'published' },
  expand: 'author',
});

const created = await posts.create({ title: 'My First Post', status: 'draft' });
const one = await posts.get(created.id, { expand: 'author' });
await posts.patch(created.id, { status: 'published' });   // merges top-level keys
await posts.delete(created.id);
```

`update` and `patch` both merge into the stored data; neither replaces the record.

## Search

```typescript
// Full-text (Tantivy) and autocomplete
await posts.searchRecordsWithOSE('rust websockets', { per_page: 10 });
await posts.searchRecordsInstantlyWithOSE('rus');

// Aggregation query engine — the query object is the request body
const stats = await client.collection('sales').searchRecordsWithSQLQueryEngine({
  select: [{ fn: 'sum', field: 'amount', as: 'total_revenue' }, 'category'],
  where: { status: 'completed' },
  group_by: ['category'],
});

// Vector / semantic search
await posts.searchVectorWithText('how do websockets work', { per_page: 5 });
await posts.searchVectorWithVector('embedding', [0.12, -0.98]);
await posts.searchImageVectorWithImage(base64Jpeg, 10);
await posts.getVector(recordId);
```

## Files

```typescript
const stored = await client.files.upload(file);
stored.filename;                                          // name the server assigned

const publicUrl = client.files.getFileUrl(stored.filename, { thumb: 'small', format: 'webp' });
const signedUrl = await client.files.getFileUrl(stored.filename, { signed: true, expiresIn: 3600 });

// Chunked, resumable (TUS) upload with progress
const control = client.files.uploadResumable(bigFile, { onProgress: (p) => console.log(p.percentage) });
await control.promise;                                    // { id, url, filename }

// Social preview images
const ogUrl = client.files.getOpenGraphUrl('blog-card', [{ type: 'text', value: 'Hello', target: 'title' }]);
```

## Scripts and webhooks

```typescript
// Run a script by name; __method__ switches the HTTP verb
await client.scripts.run('calculate-invoice', { subtotal: 1500, tax_rate: 0.15 });

// The fluent bridge for scripts that expose a small REST surface
const hook = client.webhook('orders');
await hook.post({ order_id: 42 });
await hook.put('/42', { status: 'shipped' });
await hook.get('/42');
```

## AI

```typescript
const { result } = await client.ai.run('translate-text', {
  text: 'Hello, how are you today?',
  target_language: 'French',
});

// Streaming: onChunk fires per token
await client.ai.run('summarise', { text }, (chunk) => process.stdout.write(chunk));

// Architect sessions run against a sandbox
const sandbox = client.sandbox('session-id');
await sandbox.ai.chat('add a likes field to posts', 'gpt-4o');
await sandbox.ai.applySessionChanges();
```

## Real-time

```typescript
import { ApexKitRealtimeWSClient, ApexKitRealtimeSSEClient } from '@apexkit/sdk';

const realtime = new ApexKitRealtimeWSClient(client.baseUrl, client.getToken());
realtime.connect();

const off = realtime.subscribe({ collectionId: 'posts', eventType: 'Insert' });
realtime.subscribe({ channel: 'lobby', customEvent: 'UserTyping' });
realtime.sendSignal('lobby', 'UserTyping', { user: 'Ada' });

realtime.onEvent((msg) => {
  if (msg.type === 'Insert') console.log(msg.payload.data);
  if (msg.type === 'Custom') console.log(msg.payload.event, msg.payload.data);
});

off();
realtime.disconnect();   // stops reconnecting

const sse = new ApexKitRealtimeSSEClient(client.baseUrl, client.getToken());
sse.connect({ collection: 'posts', eventName: 'Insert' });
sse.onEvent((msg) => console.log(msg));
```

## Errors

```typescript
import { ApexError } from '@apexkit/sdk';

try {
  await client.collection('posts').get(999);
} catch (err) {
  if (err instanceof ApexError) {
    console.error(err.status, err.code, err.message, err.details);
  }
}
```

## Development

```bash
npm install
npm run lint    # tsc --noEmit
npm run test    # builds, then runs node --test against dist/
npm run build   # tsup -> dist/index.js, dist/index.cjs, dist/index.d.ts
```

## License

MIT
