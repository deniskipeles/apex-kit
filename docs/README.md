# ApexKit documentation

Every page in this folder ships inside the binary: the build embeds `docs/`, seeds
the read-only `_docs` collection on startup and exposes it through the
[`apexkit-docs` webhook](reference/docs-search.md). Edit the Markdown here and both
the repository and the running API agree.

## Where to start

| If you want to | Read |
| :--- | :--- |
| Understand what ApexKit is | [getting-started/introduction.md](getting-started/introduction.md) |
| Run it locally in five minutes | [getting-started/getting-started.md](getting-started/getting-started.md) |
| Click through the dashboard | [getting-started/dashboard-tour.md](getting-started/dashboard-tour.md) |
| Deploy to production | [getting-started/deployment.md](getting-started/deployment.md) |
| Call the API from an app | [api/rest-api.md](api/rest-api.md) |
| Write server-side JavaScript | [guides/edge-functions.md](guides/edge-functions.md) |
| Learn the query dialect | [guides/query-engine.md](guides/query-engine.md) |
| Search these docs from code | [reference/docs-search.md](reference/docs-search.md) |

## Sections

| Section | Covers | Pages |
| :--- | :--- | :--- |
| [`getting-started/`](getting-started/) | install, first collection, dashboard tour, deployment | 4 |
| [`guides/`](guides/) | the product surface: data, queries, auth, tenancy, realtime, storage, scripting, AI, replication, backup | 11 |
| [`api/`](api/) | REST, GraphQL and the JavaScript SDK | 3 |
| [`frameworks/`](frameworks/) | React, Vue, Svelte and Angular integration | 4 |
| [`examples/`](examples/) | complete app walkthroughs built on the API | 12 |
| [`reference/`](reference/) | CLI, documentation search, BaaS comparisons | 3 |
| [`scripting-engine/`](scripting-engine/README.md) | the QuickJS runtime: lifecycle, globals, Node modules, network guard, limits | 7 |
| [`sdk/`](sdk/README.md) | typed SDK reference for `apex.collection(...)` and friends | 8 |
| [`v0_1_0/`](v0_1_0/README.md) | frozen snapshot of the integer-ID release. Read-only history | 31 |

## Getting started

| Page | What it covers |
| :--- | :--- |
| [introduction.md](getting-started/introduction.md) | what ApexKit is, the moving parts, when to reach for it |
| [getting-started.md](getting-started/getting-started.md) | binary install, first collection, first record, first script |
| [dashboard-tour.md](getting-started/dashboard-tour.md) | annotated tour of every Admin UI screen |
| [deployment.md](getting-started/deployment.md) | single-node and cloud deployment, TLS, reverse proxy, backups |

## Guides

| Page | What it covers |
| :--- | :--- |
| [database-collections.md](guides/database-collections.md) | collections, field types, schema rules, relations |
| [query-engine.md](guides/query-engine.md) | ApexQuery v2: sources, filters, aggregates, windows, CTEs, expands, limits, v1 migration |
| [auth-security.md](guides/auth-security.md) | users, API keys, JWT, policy evaluation, row-level security |
| [multi-tenancy.md](guides/multi-tenancy.md) | tenants, sandboxes, isolation model, per-tenant routing |
| [realtime.md](guides/realtime.md) | WebSocket subscriptions, event payloads, custom events |
| [file-storage.md](guides/file-storage.md) | uploads, thumbnails, presigned access, storage backends |
| [edge-functions.md](guides/edge-functions.md) | hooks, webhooks, cron, queues and the `$` globals |
| [ai-features.md](guides/ai-features.md) | AI actions, grounding metadata, embeddings, vector search |
| [replication-grpc.md](guides/replication-grpc.md) | master-replica replication over gRPC |
| [backup-cli.md](guides/backup-cli.md) | `apexkit backup` / `restore`: what is captured and how to verify it |
| [pro-guide.md](guides/pro-guide.md) | internals: storage layout, WAL, write path, performance tuning |

## API

| Page | What it covers |
| :--- | :--- |
| [rest-api.md](api/rest-api.md) | every REST route, payload and status code |
| [graphql-api.md](api/graphql-api.md) | schema, resolvers, filtering and pagination |
| [javascript-sdk.md](api/javascript-sdk.md) | the browser/node client over the REST API |

## Frameworks

| Page | What it covers |
| :--- | :--- |
| [react.md](frameworks/react.md) | auth flow, data hooks and deployment notes for React |
| [vue.md](frameworks/vue.md) | same, for Vue 3 |
| [svelte.md](frameworks/svelte.md) | same, for SvelteKit |
| [angular.md](frameworks/angular.md) | same, for Angular |

## Examples

| Page | What it covers |
| :--- | :--- |
| [README.md](examples/README.md) | how the examples fit together and which features each one exercises |
| [ai-kb.md](examples/ai-kb.md) | AI-powered SaaS knowledge base |
| [booking.md](examples/booking.md) | event booking with capacity and payments |
| [dam.md](examples/dam.md) | digital asset management |
| [ecommerce.md](examples/ecommerce.md) | multi-tenant storefront |
| [finance.md](examples/finance.md) | personal finance tracker |
| [forum.md](examples/forum.md) | community forum with AI moderation |
| [iot.md](examples/iot.md) | IoT sensor dashboard |
| [lms.md](examples/lms.md) | learning management system |
| [portfolio.md](examples/portfolio.md) | portfolio site with CMS |
| [ticketing.md](examples/ticketing.md) | customer support ticketing |
| [whiteboard.md](examples/whiteboard.md) | realtime collaborative whiteboard |

## Reference

| Page | What it covers |
| :--- | :--- |
| [cli.md](reference/cli.md) | every subcommand and flag of the single binary |
| [docs-search.md](reference/docs-search.md) | the `_docs` collection and the `apexkit-docs` webhook |
| [comparisons.md](reference/comparisons.md) | how ApexKit compares with hosted BaaS platforms |

## Scripting engine

| Page | What it covers |
| :--- | :--- |
| [README.md](scripting-engine/README.md) | orientation and the execution lifecycle |
| [architecture.md](scripting-engine/architecture.md) | how a request reaches a script and what the runtime guarantees |
| [runtime-api.md](scripting-engine/runtime-api.md) | every global: `$db`, `$root`, `$req`, `$res`, `$ai`, `$cmd`, `$queue` |
| [node-modules.md](scripting-engine/node-modules.md) | which Node modules are importable and what they cost |
| [network-policy.md](scripting-engine/network-policy.md) | the egress allowlist and how requests are gated |
| [sandbox-and-limits.md](scripting-engine/sandbox-and-limits.md) | CPU, memory, wall-clock and payload limits |
| [migration-guide.md](scripting-engine/migration-guide.md) | moving v0.1 scripts onto the current runtime |

## SDK

| Page | What it covers |
| :--- | :--- |
| [README.md](sdk/README.md) | install, initialise, the shape of the client, errors, conventions |
| [auth.md](sdk/auth.md) | sign-up, sign-in, verification, session handling |
| [collections.md](sdk/collections.md) | records, pagination, full-text, vector search, relations, query engine |
| [files.md](sdk/files.md) | uploads, resumable uploads, file URLs, OpenGraph, orphans |
| [scripts.md](sdk/scripts.md) | server-side scripts, the webhook bridge, templates |
| [ai.md](sdk/ai.md) | AI actions, streaming, Architect sessions, plugins |
| [realtime.md](sdk/realtime.md) | WebSocket and SSE clients |
| [admin-system.md](sdk/admin-system.md) | admin, system, storage, backups, tenants, sandboxes, logs |
| [types.md](sdk/types.md) | every exported TypeScript type |
| [apexkit-browser-library.md](sdk/apexkit-browser-library.md) | the dependency-free `apex.js` browser client |

## Conventions

- **One topic per page.** A page owns a surface; when the surface moves, the page moves
  with it in the same commit.
- **State current behaviour, not history.** Changelog prose belongs in the git log.
- **Tables for endpoints, fields and limits.** They stay reviewable in a diff.
- **Relative links only.** Every page links to its neighbours with a path relative to
  its own folder, so the tree can be read on GitHub or served from any base URL.
- **`v0_1_0/` is frozen.** It documents the integer-ID release; fix current pages
  instead of editing the snapshot.

The maintenance rules that bind contributors live in `AGENTS.md` §14 in the
repository root; `docs/` is synced to the public download repo without it.
