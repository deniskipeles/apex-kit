# @apexkit/sdk Documentation

Welcome to the `@apexkit/sdk` documentation. This SDK provides a type-safe, powerful interface to interact with ApexKit's REST, GraphQL, and Real-time APIs.

## Table of Contents

- [Getting Started](README.md)
  - [Installation](README.md#installation)
  - [Initialization](README.md#initialization)
  - [Multi-Tenancy & Scoping](README.md#multi-tenancy--scoping)
- [Authentication](auth.md)
  - [Login / Register](auth.md#login--register)
  - [OAuth (GitHub/Google)](auth.md#oauth-githubgoogle)
  - [Identity & Profile Management](auth.md#identity--profile-management)
  - [Password Resets](auth.md#password-resets)
- [Collections & Records](collections.md)
  - [Listing Records](collections.md#1-listing-records)
  - [CRUD Operations](collections.md#2-crud-operations)
  - [Full-Text Search](collections.md#3-full-text-search-tantivy--ose)
  - [Multimodal Vector Search](collections.md#4-multimodal-vector-search-ai)
  - [GraphQL Queries & Mutations](collections.md#5-graphql-queries--mutations)
  - [Graph Relationships](collections.md#6-graph-relationships)
  - [SQL Analytical Query Engine](collections.md#7-sql-analytical-query-engine)
- [Real-time API](realtime.md)
  - [WebSocket client](realtime.md#websocket-client-apexkitrealtimewsclient)
  - [Subscribing to events](realtime.md#subscribing-to-events)
  - [Signaling (client-to-client)](realtime.md#signaling-client-to-client-broadcast)
  - [SSE client](realtime.md#sse-client-apexkitrealtimesseclient)
- [AI & Scripts](ai-scripts.md)
  - [AI Actions](ai-scripts.md#1-ai-actions-llm-templates)
  - [Architect sessions](ai-scripts.md#2-architect-collaborative-development-ai-sessions)
  - [Server-side scripts](ai-scripts.md#3-server-side-scripts--custom-logic)
  - [UI templates](ai-scripts.md#4-ui-templates)
- [Admin & System](admin-system.md)
  - [Collections & schemas](admin-system.md#1-collection--schema-management)
  - [Users & roles](admin-system.md#3-user--role-management)
  - [Storage & files](admin-system.md#6-s3--local-storage-files)
  - [API keys](admin-system.md#7-api-keys-composite-scopes)
  - [Backups & restores](admin-system.md#8-backups--restores)
- [API Reference (Types)](types.md)
- [Browser client (`apex.js`)](apexkit-browser-library.md)
  - [Installation & setup](apexkit-browser-library.md#1-installation--setup)
  - [Reactive state (`$apex.state`)](apexkit-browser-library.md#2-reactive-state-store-apexstate)
  - [Authentication (`$apex.auth`)](apexkit-browser-library.md#3-authentication-apexauth)
  - [Collections & records](apexkit-browser-library.md#4-collections--record-operations)

## Installation

```bash
npm install @apexkit/sdk
# or
yarn add @apexkit/sdk
# or
pnpm add @apexkit/sdk
```

## Initialization

The main entry point is the `ApexKit` class.

```typescript
import { ApexKit } from '@apexkit/sdk';

const apex = new ApexKit('https://api.your-app.com');

// Set an existing token if available
apex.setToken('YOUR_JWT_TOKEN');
```

### Constructor

`new ApexKit(baseUrl: string, scopeType: ScopeType = 'root', scopeId: string = '')`

- `baseUrl`: The base URL of your ApexKit instance.
- `scopeType`: Defaults to `'root'`. Can also be `'tenant'` or `'sandbox'`.
- `scopeId`: The identifier for the tenant or sandbox.

## Multi-Tenancy & Scoping

ApexKit is designed for multi-tenancy from the ground up. You can easily switch contexts using the `tenant()` and `sandbox()` methods.

```javascript
// Target a specific tenant
const tenant = apex.tenant('client-alpha');

// Target a sandbox session
const sandbox = apex.sandbox('session-uuid-123');

// List records within the tenant's context
const records = await tenant.collection('posts').list();
```

### Scoping Methods

- `apex.tenant(tenantId: string): ApexKit`: Returns a new `ApexKit` instance scoped to the specified tenant.
- `apex.sandbox(uuid: string): ApexKit`: Returns a new `ApexKit` instance scoped to the specified sandbox session.
- `apex.scope`: Getter that returns the current `Scope` object `{ type, id }`.
