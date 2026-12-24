# API Reference (Types)

Every type exported by `@apexkit/sdk`, in declaration order. Interfaces are structural — the
server may send extra fields, so most carry an index signature and you can rely only on the
fields listed here.

```ts
import type {
  ScopeType, Scope, User, AuthResponse, BaseRecord, TypedRecord, ListResult, QueryOptions,
  SchemaField, Collection, StoredFile, InstantResult, Script, Template, SandboxMetadata,
  AiAction, AiSession, Plugin, ApiKey, SystemLog, SiteFile, SubscriptionFilter,
  ResumableUploadOptions, ResumableUploadControl,
} from '@apexkit/sdk';

import { ApexKit, ApexError, ApexKitRealtimeWSClient, ApexKitRealtimeSSEClient } from '@apexkit/sdk';
```

## Scope

### `ScopeType`

```ts
type ScopeType = 'root' | 'tenant' | 'sandbox';
```

### `Scope`

```ts
interface Scope {
  type: ScopeType;
  id: string;      // '' for root, the tenant id or sandbox uuid otherwise
}
```

## Auth

### `User`

```ts
interface User {
  id: string;
  email: string;
  role: string;
  scope: string;                       // 'root' | 'tenant:<id>' | 'sandbox:<id>'
  metadata?: Record<string, any>;
  last_active?: string;
  [key: string]: any;
}
```

### `AuthResponse`

```ts
interface AuthResponse {
  token: string;
  user: User;
}
```

## Records

### `BaseRecord`

```ts
interface BaseRecord {
  id: string;
  created: string;
  updated: string;
  [key: string]: any;
}
```

### `TypedRecord`

The shape every record endpoint returns: your payload lives under `data`.

```ts
interface TypedRecord<TData = any, TExpand = any> {
  id: string;
  data: TData;
  expand?: TExpand;
  created: string;
  updated: string;
  [key: string]: any;
}
```

### `ListResult`

```ts
interface ListResult<T> {
  items: T[];
  total: number;
  page?: number;
  per_page?: number;
}
```

### `QueryOptions`

```ts
interface QueryOptions {
  page?: number;
  per_page?: number;
  sort?: string;                        // '-created' for descending
  filter?: string | Record<string, any>;
  expand?: string;
  fields?: string;
  [key: string]: any;                   // extra keys are sent as query params
}
```

### `InstantResult`

```ts
interface InstantResult {
  id: number;
  score: number;
  snippet: Record<string, any>;         // the record data lives here, not under `data`
}
```

## Collections & schema

### `SchemaField`

```ts
interface SchemaField {
  name: string;
  type: string;                         // 'string' | 'number' | 'bool' | 'date' | 'json' | 'relation' | ...
  required: boolean;
  unique?: boolean;
  options?: string[];
  [key: string]: any;                   // ose_indexed, sql_indexed, vector flags, defaults
}
```

### `Collection`

```ts
interface Collection {
  id: string;
  name: string;
  type: string;
  schema: {
    fields: Record<string, SchemaField>;
    relations?: Record<string, any>;
    policies?: {
      read: string;
      create: string;
      update: string;
      delete: string;
    };
  };
  created: string;
  updated: string;
}
```

## Storage

### `StoredFile`

```ts
interface StoredFile {
  id: string;
  filename: string;                     // pass this to files.getFileUrl()
  original_name: string;
  mime_type: string;
  size: number;
  url: string;
  created_at: string;
}
```

### `ResumableUploadOptions`

```ts
interface ResumableUploadOptions {
  chunkSize?: number;                   // bytes, default 524288 (512 KB)
  metadata?: Record<string, string>;    // extra TUS metadata
  onProgress?: (progress: { bytesUploaded: number; bytesTotal: number; percentage: number }) => void;
  onSuccess?: (file: { id: string; url: string; filename: string }) => void;
  onError?: (error: Error) => void;
}
```

### `ResumableUploadControl`

```ts
interface ResumableUploadControl {
  pause: () => void;
  resume: () => Promise<void>;
  abort: () => Promise<void>;
  promise: Promise<{ id: string; url: string; filename: string }>;
}
```

### `SiteFile`

```ts
interface SiteFile {
  path: string;
  size: number;
}
```

## Scripts & templates

### `Script`

```ts
interface Script {
  id: string;
  name: string;
  trigger_type: string;
  code: string;
  active: boolean;
  target_collection?: string;
}
```

### `Template`

```ts
interface Template {
  id: string;
  slug: string;
  content: string;
  script_id?: string;
}
```

## AI

### `AiAction`

```ts
interface AiAction {
  id: string;
  slug: string;
  name: string;
  model: string;
  system_prompt?: string;
  template: string;
  config?: any;
}
```

### `AiSession`

```ts
interface AiSession {
  id: string;
  name: string;
  messages: Array<{ role: 'user' | 'assistant'; content: string }>;
  current_manifest?: any;
  diff_summary?: string;
  last_error?: string;
  created_at: string;
}
```

### `Plugin`

```ts
interface Plugin {
  id: string;
  name: string;
  version: string;
  description?: string;
  manifest: any;
  created_at: string;
}
```

## Admin & system

### `ApiKey`

```ts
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

  // legacy fields kept for older responses
  prefix?: string;
  role?: string;
  scope?: string;
  created?: string;
}
```

### `SandboxMetadata`

```ts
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
```

### `SystemLog`

```ts
interface SystemLog {
  id: string;
  level: 'info' | 'warning' | 'error' | 'success';
  message: string;
  source: string;
  timestamp: string;
  meta?: any;
}
```

## Real-time

### `SubscriptionFilter`

```ts
interface SubscriptionFilter {
  topic?: string;                       // manual multiplexing key
  collectionId?: number | string;
  recordId?: number;
  eventType?: string;
  dataFilter?: Record<string, any>;
  channel?: string;
  customEvent?: string;
}
```

## Classes

### `ApexKit`

```ts
class ApexKit<TCollections extends Record<string, any> = Record<string, any>,
              TExpands extends Record<string, any> = Record<string, any>> {
  constructor(baseUrl: string, scopeType?: ScopeType, scopeId?: string);
  readonly baseUrl: string;
  readonly scope: Scope;

  setHeader(key: string, value: string): this;
  setHeaders(headers: Record<string, string>): this;
  removeHeader(key: string): this;
  clearHeaders(): this;
  getHeaders(): Record<string, string>;

  tenant(tenantId: string): ApexKit<TCollections, TExpands>;
  sandbox(uuid: string): ApexKit<TCollections, TExpands>;
  setToken(token: string, user?: User): void;
  getToken(): string | null;
  getUser(): User | null;

  graphql(query: string, variables?: any): Promise<any>;

  collection<T extends string>(id: T): CollectionHandle;
  webhook(name: string): WebhookHandle;

  readonly auth: AuthNamespace;
  readonly admins: AdminNamespace;
  readonly ai: AiNamespace;
  readonly scripts: ScriptsNamespace;
  readonly templates: TemplatesNamespace;
  readonly files: FilesNamespace;
  readonly logs: LogsNamespace;
  readonly sites: SitesNamespace;
  readonly utils: UtilsNamespace;
}
```

### `ApexError`

```ts
class ApexError extends Error {
  name: 'ApexError';
  status: number;                       // HTTP status, 500 when unavailable
  code?: string | undefined;            // server `error` code, 'graphql_error' for GraphQL
  details?: any;                        // server `details`, or the GraphQL errors array
  constructor(message: string, status?: number, code?: string, details?: any);
}
```

### `ApexKitRealtimeWSClient`

```ts
class ApexKitRealtimeWSClient {
  constructor(url: string, token: string | null);
  isConnected: boolean;
  connect(): void;
  disconnect(): void;
  subscribe(filter: SubscriptionFilter): () => void;
  unsubscribe(filter: SubscriptionFilter | '*'): void;
  sendSignal(channel: string, eventName: string, data: any): void;
  search(collectionId: number | string, query: string, limit?: number): Promise<InstantResult[]>;
  onEvent(callback: (msg: any) => void): () => void;
}
```

### `ApexKitRealtimeSSEClient`

```ts
class ApexKitRealtimeSSEClient {
  constructor(baseUrl: string, token?: string | null);
  connect(options?: {
    channel?: string;
    eventName?: string;
    filter?: string | Record<string, any>;
    collection?: string | number;
  }): void;
  disconnect(): void;
  onEvent(callback: (msg: any) => void): () => void;
}
```
