# Admin, System & Files

`apex.admins` is the root-scope toolkit: schema, configuration, users, settings, storage
utilities, backups, API keys, system maintenance, import/export, WASM plugins, tenants and
sandboxes. `apex.logs`, `apex.sites` and `apex.utils` sit alongside it here because they are
also operator-facing.

Every call needs admin rights. On a tenant or sandbox client these routes hit the scoped
database, so "all collections" means all collections in that scope.

## Collections & schema

| Method | Endpoint | Returns |
| --- | --- | --- |
| `listCollections()` | `GET /collections` | `Collection[]` |
| `createCollection(name, schema)` | `POST /collections` | `Collection` |
| `getCollection(id)` | `GET /collections/{id}` | `Collection` |
| `updateCollection(id, payload)` | `PUT /collections/{id}` | `Collection` |
| `patchCollection(id, payload)` | `PATCH /collections/{id}` | `Collection` |
| `deleteCollection(id)` | `DELETE /collections/{id}` | raw response |

```ts
const collections = await apex.admins.listCollections();

await apex.admins.createCollection('posts', {
  fields: {
    title: { type: 'string', required: true },
    views: { type: 'number', required: false, ose_indexed: true },
  },
  policies: { read: 'public', create: 'admin', update: 'admin', delete: 'admin' },
});

await apex.admins.patchCollection(collectionId, { schema: /* full schema */ });
```

`updateCollection` (PUT) and `patchCollection` (PATCH) both send the payload as-is; the server
decides which fields change. The field-type vocabulary (`string`, `number`, `bool`, `date`,
`json`, `relation`, `owner`, `ose_indexed`, `sql_indexed`, vector fields) is documented in
[../guides/database-collections.md](../guides/database-collections.md).

## Configuration store

| Method | Endpoint | Returns |
| --- | --- | --- |
| `listConfigs()` | `GET /admin/config` | `any[]` |
| `setConfig(key, value, encrypt)` | `POST /admin/config` | raw response |
| `deleteConfig(key)` | `DELETE /admin/config/{key}` | raw response |

```ts
const configs = await apex.admins.listConfigs();
await apex.admins.setConfig('smtp_host', 'smtp.example.com', false);
await apex.admins.setConfig('stripe_secret', 'sk_live_...', true);   // encrypted at rest
await apex.admins.deleteConfig('smtp_host');
```

`encrypt` is required (no default) — pass `false` deliberately for non-secrets. The key is
URL-encoded before it goes into the path.

## Settings

| Method | Endpoint | Returns |
| --- | --- | --- |
| `getSettings()` | `GET /admin/settings` | settings object |
| `updateSettings(settings)` | `PUT /admin/settings` | settings object |
| `patchSettings(settings)` | `PATCH /admin/settings` | settings object |

```ts
const settings = await apex.admins.getSettings();
await apex.admins.patchSettings({ app_name: 'Acme' });
```

`updateSettings` sends **all** keys, so read first and spread if you only mean to change one:
`updateSettings({ ...settings, app_name: 'Acme' })`. `patchSettings` merges server-side and is
usually what you want. Settings drive auth policy (email verification, OAuth providers), SMTP,
rate limits, storage backend and AI model defaults.

## Users

| Method | Endpoint | Returns |
| --- | --- | --- |
| `registerUser(email, password?, role?, metadata?)` | `POST /auth/register` | `AuthResponse` |
| `updateUser(id, email?, password?, role?, metadata?)` | `PATCH /admin/users/{id}` | `User` |
| `listUsers(options?)` | `GET /admin/users` | `ListResult<User>` |
| `deleteUser(id)` | `DELETE /admin/users/{id}` | raw response |

```ts
const { items, total } = await apex.admins.listUsers({ page: 1, per_page: 20, filter: { role: 'admin' } });

await apex.admins.registerUser('new@example.com', 'temp-pass', 'editor', { team: 'ops' });
await apex.admins.updateUser(userId, undefined, undefined, 'admin');   // positional
await apex.admins.deleteUser(userId);
```

`updateUser` takes **positional** arguments, not an object: pass `undefined` to leave a field
alone. `registerUser` reuses the public `/auth/register` route, so the created account lives in
the scope of the client you call it on.

## Storage utilities

| Method | Endpoint | Returns |
| --- | --- | --- |
| `testS3StorageConnection(config)` | `POST /admin/storage/test` | raw response |
| `migrateStorage(source, destination)` | `POST /admin/storage/migrate` | `any` |

```ts
await apex.admins.testS3StorageConnection({
  provider: 's3', bucket: 'acme', region: 'eu-west-1',
  access_key: '...', secret_key: '...',
});

await apex.admins.migrateStorage('local', 's3');
```

Test before you migrate, and migrate during a quiet window — it copies files, it does not move
them, so the old backend keeps working until you change the setting.

## Backups

| Method | Endpoint | Returns |
| --- | --- | --- |
| `createBackup()` | `POST /admin/backup` | raw response |
| `listBackups()` | `GET /admin/backups` | `{ name, size, created }[]` |
| `restoreFromFile(filename)` | `POST /admin/restore-file` | raw response |
| `restoreBackup(file)` | `POST /admin/restore` | raw response |
| `downloadBackup(filename)` | `GET /admin/backups/{filename}` | `Blob` |

```ts
await apex.admins.createBackup();

const backups = await apex.admins.listBackups();
const blob = await apex.admins.downloadBackup(backups[0].name);

await apex.admins.restoreFromFile('backup-2026-01-01.zip');     // archive already on the server
await apex.admins.restoreBackup(fileFromInput);                 // upload and restore
```

Restores replace the current data. In CI or scripts, restore into a sandbox, not root.
`downloadBackup` throws a plain `Error('Download failed')` on a non-2xx response.

## API keys

| Method | Endpoint | Returns |
| --- | --- | --- |
| `listApiKeys()` | `GET /admin/keys` | `ApiKey[]` |
| `createApiKey(name, role?, scope?, bypass_cors?, env_type?, roles?, target_tenant?)` | `POST /admin/keys` | `{ key, info }` |
| `updateApiKey(id, updates)` | `PUT /admin/keys/{id}` | raw response |
| `deleteApiKey(id)` | `DELETE /admin/keys/{id}` | raw response |

```ts
const { key, info } = await apex.admins.createApiKey(
  'deploy-bot',              // name
  'admin',                   // role
  'root',                    // scope
  true,                      // bypass_cors
  'sys',                     // env_type: 'sys' | 'tnnt' | 'sk' | 'pk'
  ['admin'],                 // roles
  undefined                  // target_tenant
);

const client = new ApexKit('https://api.example.com').setHeader('x-api-key', key);
```

The plaintext `key` is returned **once** — store it then; `info` is the `ApiKey` record.
Positional arguments make this call easy to get wrong, so pass all seven or use a spread of
named locals. `updateApiKey` accepts a partial `ApiKey` (rename, rotate roles, revoke with
`status: 'revoked'`).

## System operations

| Method | Endpoint | Returns |
| --- | --- | --- |
| `reloadSystem(target)` | `POST /admin/system/reload` | raw response |
| `testEmail(email, templateType?)` | `POST /admin/smtp/test` | raw response |
| `reIndex(collectionId)` | `POST /admin/collections/{id}/reindex` | raw response |
| `revectorizeCollection(collectionId, force?)` | `POST /admin/collections/{id}/revectorize` | raw response |
| `flushVectors(model)` | `POST /admin/vectors/flush` | `{ success, deleted }` |

```ts
await apex.admins.reloadSystem('settings');        // or 'scripts', null for everything
await apex.admins.testEmail('ops@example.com', 'welcome');
await apex.admins.reIndex(collectionId);           // rebuild the Tantivy index
await apex.admins.revectorizeCollection(collectionId, true);
await apex.admins.flushVectors('text-embedding-3-small');
```

- `reIndex` requires a collection id — there is no global reindex route.
- `revectorizeCollection` re-embeds every record; `force: true` redoes vectors that already
  exist. This is the expensive one.
- `flushVectors` deletes stored vectors for one model so they can be recomputed.

## Import / export

| Method | Endpoint | Returns |
| --- | --- | --- |
| `importData(collectionName, file)` | `POST /admin/import-data` | raw response |
| `importSchema(file, strategy?)` | `POST /admin/import-schema` | raw response |
| `exportSchema()` | `GET /admin/export-schema` | `Blob` |

```ts
await apex.admins.importData('posts', csvFile);
await apex.admins.importSchema(schemaJson, 'overwrite');   // 'skip' (default) | 'overwrite' | 'error'

const schemaDump = await apex.admins.exportSchema();
```

`importData` posts `collection_name` plus `file` as multipart. The strategy only matters when a
collection in the archive already exists.

## WASM plugins

| Method | Endpoint | Returns |
| --- | --- | --- |
| `listWasm()` | `GET /admin/wasm` | `any[]` |
| `uploadWasm(name, file)` | `POST /admin/wasm/upload` | raw response |
| `fetchWasm(url, name?)` | `POST /admin/wasm/fetch` | raw response |
| `deleteWasm(name)` | `DELETE /admin/wasm/{name}` | raw response |

```ts
await apex.admins.uploadWasm('image-tools', wasmFile);
await apex.admins.fetchWasm('https://example.com/plugin.wasm', 'image-tools');

const installed = await apex.admins.listWasm();
await apex.admins.deleteWasm('image-tools');
```

`fetchWasm` downloads server-side from a URL you supply — use it for artefacts you trust, and
prefer `uploadWasm` in CI so the binary passes through your own pipeline.

## Dashboard

```ts
const stats = await apex.admins.getDashboardStats();   // GET /admin/dashboard
```

Counts and activity used by the admin UI landing page.

## Tenants

| Method | Endpoint | Returns |
| --- | --- | --- |
| `createTenant(tenantId)` | `POST /admin/tenants` | raw response |
| `listTenants()` | `GET /admin/tenants` | `any[]` |
| `updateTenant(id, data)` | `PATCH /admin/tenants/{id}` | raw response |
| `updateTenantStatus(id, status)` | `PATCH /admin/tenants/{id}/status` | raw response |
| `deleteTenant(id)` | `DELETE /admin/tenants/{id}` | raw response |

```ts
await apex.admins.createTenant('acme');
const tenants = await apex.admins.listTenants();
await apex.admins.updateTenantStatus('acme', 'suspended');   // 'active' | 'suspended' | 'archived'
```

Creating a tenant provisions its own database; then use `apex.tenant('acme')` for its data.

## Sandboxes

| Method | Endpoint | Returns |
| --- | --- | --- |
| `listSandboxes()` | `GET /admin/sandboxes` | `SandboxMetadata[]` |
| `createSandbox(name, cloneStrategy, cloneRecordLimit?, model?, initialPrompt?, collections?, scripts?, templates?)` | `POST /admin/sandboxes` | `SandboxMetadata` |
| `deleteSandbox(id)` | `DELETE /admin/sandboxes/{id}` | raw response |
| `publishSandbox(id)` | `POST /admin/sandboxes/{id}/publish` | `Plugin` |

```ts
const sandbox = await apex.admins.createSandbox(
  'try-new-schema', 'full', 500, 'gpt-4o', 'add a likes column',
  ['posts'], ['render-post'], ['post-card']
);

const client = apex.sandbox(sandbox.id);
await client.ai.chat('also add a draft flag', 'gpt-4o');
await client.ai.applySessionChanges();

await apex.admins.publishSandbox(sandbox.id);   // promote the result to a plugin
await apex.admins.deleteSandbox(sandbox.id);
```

`cloneStrategy` decides what gets copied (`'full'`, `'schema'`, ...); `cloneRecordLimit` caps
rows per collection. Sandboxes expire — check `expires_at` on `SandboxMetadata`.

## Logs

```ts
const page = await apex.logs.list(
  1,        // page
  50,       // per_page
  'error',  // level: 'info' | 'warning' | 'error' | 'success' ('' for all)
  '',       // source
  '',       // search text
  'system'  // type: 'system' | 'audit' (server-defined)
);
```

Empty strings are dropped from the query string. Returns the paged log envelope with
`SystemLog`-shaped entries.

## Static site deployment

| Method | Endpoint | Returns |
| --- | --- | --- |
| `deploy(file)` | `POST /admin/site/deploy` | raw response |
| `listFiles()` | `GET /admin/site/files` | `SiteFile[]` |
| `delete(path)` | `DELETE /admin/site/files?path=` | raw response |

```ts
await apex.sites.deploy(siteZip);                 // upload a built site bundle
const files = await apex.sites.listFiles();       // [{ path, size }]
await apex.sites.delete('blog/index.html');
```

Deploying replaces the served site; the last successful deploy is what visitors get.

## Utils

```ts
apex.utils.stripHtmlTags('<p>Hello <b>world</b></p>');   // 'Hello world'
```

Uses `DOMParser` in the browser and a regex fallback in Node, so the output can differ slightly
for malformed markup. Empty input returns `''`.

## Types

```ts
interface Collection {
  id: string;
  name: string;
  type: string;
  schema: {
    fields: Record<string, SchemaField>;
    relations?: Record<string, any>;
    policies?: { read: string; create: string; update: string; delete: string };
  };
  created: string;
  updated: string;
}

interface ApiKey {
  id: string;
  name: string;
  created_at: string;
  tenant_id: string;
  key_id: string;
  issuer: 'root' | 'tnt' | string;
  env_type: 'sys' | 'tnnt' | 'sk' | 'pk' | string;
  roles: string[];
  status: 'active' | 'revoked' | string;
  bypass_cors: boolean;
  prefix?: string;
  role?: string;
  scope?: string;
  created?: string;
}

interface SandboxMetadata {
  id: string;
  name: string | null;
  status: string;
  expires_at: string | null;
  scope: string;
  tenant_id: string | null;
  current_storage_mb: number;
  max_storage_mb: number;
}

interface SiteFile {
  path: string;
  size: number;
}
```

The rest — `SchemaField`, `SystemLog`, `Plugin` — are in [types.md](types.md).
