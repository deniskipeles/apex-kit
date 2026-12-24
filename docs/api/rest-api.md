# REST API Reference

ApexKit automatically generates a RESTful API for every collection. This guide covers the standard endpoints and parameters.

## Base URL
All API requests are prefixed with `/api/v1`.

## Collection Endpoints

For a collection named `posts`:

| Method | Endpoint | Description |
| :--- | :--- | :--- |
| `GET` | `/collections/posts/records` | List records with pagination and filtering. |
| `GET` | `/collections/posts/records/:id` | Get a single record by ID. |
| `POST` | `/collections/posts/records` | Create a new record. |
| `PUT` | `/collections/posts/records/:id` | Update an existing record (full update). |
| `PATCH` | `/collections/posts/records/:id` | Partially update a record. |
| `DELETE` | `/collections/posts/records/:id` | Delete a record. |

## Query Parameters

### Pagination
- `page`: The page number (default: 1, minimum 1).
- `per_page`: Records per page (default: 30, capped at 100).
- `limit` / `offset`: Use these instead of `page` for raw paging; when either is present the
  `page`/`per_page` pair is ignored and `limit` defaults to 30. `offset` defaults to 0.

### Sorting
Use `-` for descending order.
- `?sort=-created,title`

### Filtering
Filters can be simple key-value pairs or complex JSON objects.
- `?filter={"status": "active"}`
- `?filter={"price": {"$gt": 100}}` (Advanced comparison)

### Expansion
Fetch related records in one request.
- `?expand=author,comments.user`

### Field Projection
Trim the payload with a comma-separated field list. A `-` prefix excludes a field instead of
including it, and dot paths reach into related records.
- `?fields=title,created,author.name`
- `?fields=-internal_meta`

## Filter Operators

Filters use MongoDB-style operators. `$in` and `$nin` take arrays and are evaluated per
element, so `{"role": {"$nin": ["guest", "banned"]}}` denies *either* value, not just the
last one. An empty `$nin` array matches every record, and an empty `$in` array matches none.

| Operator | Meaning |
| :--- | :--- |
| `$eq`, `$neq` | Equality / inequality |
| `$gt`, `$gte`, `$lt`, `$lte` | Comparisons |
| `$in`, `$nin` | In / not in a list |
| `$like` | SQL-style wildcard match |
| `$contains` | Substring match (text) |
| `$and`, `$or` | Logical composition of nested filter objects |

`$`-prefixed names are canonical; the unprefixed and `_`-prefixed spellings (`eq`, `_eq`,
`nin`, …) are accepted as aliases. A bare value (`{"status": "active"}`) means `$eq`.

An unrecognised operator is treated as `$eq` rather than rejected, so a typo such as
`{"price": {"$ge": 10}}` silently becomes `price = 10`. Double-check operator spelling when a
filter returns unexpected rows.

## Authentication Header
Include the JWT in the `Authorization` header for protected routes.
```http
Authorization: Bearer <YOUR_TOKEN>
```

## Collection Management

| Method | Endpoint | Description |
| :--- | :--- | :--- |
| `GET` | `/collections` | List collections. |
| `POST` | `/collections` | Create a collection (id, name, and `schema` fields). |
| `GET` | `/collections/{id}` | Fetch one collection with its schema. |
| `PATCH`, `PUT` | `/collections/{id}` | Update a collection. |
| `DELETE` | `/collections/{id}` | Drop a collection. |

`{id}` accepts either the collection's numeric id or its name (`posts`), which is what makes
the examples above readable. Record ids are integers as well (`INTEGER PRIMARY KEY`), so
`/records/42` is the canonical form.

## Advanced Query Endpoint

Two dialects share this endpoint. `POST /api/v1/query` always runs
[Query Engine v2](../guides/query-engine.md); `POST /api/v1/collections/{id}/query` accepts both and
picks v2 whenever the payload carries a v2 marker (`collection`, `filter`, `groupBy`,
`orderBy`, `aggregate`, `window`, `queries`, `expand`, …). The guide explains the dispatch
rule and the migration path.

The v1 body is `AdvancedQueryRequest`:

| Field | Type | Description |
| :--- | :--- | :--- |
| `select` | array | Field projection, including computed and aggregate selectors. |
| `filter` | object | Same operator syntax as the `filter` query parameter. |
| `group_by` | array | Grouping columns for aggregates. |
| `sort` | string | Sort expression; `-` prefixes descending. |
| `limit`, `offset` | number | Raw paging (takes precedence over `page`/`per_page`). |
| `pipeline` | array | Post-processing steps applied to the result set. |
| `system` | boolean | Include system fields in the projection. |
| `from` | string | Optional source override; the path `{id}` is used when omitted. |

```json
{
  "filter": { "status": { "$in": ["published", "scheduled"] } },
  "sort": "-created",
  "limit": 50,
  "select": ["title", { "count": { "count": "*" } }],
  "group_by": ["status"]
}
```

## Search

| Method | Endpoint | Description |
| :--- | :--- | :--- |
| `GET` | `/collections/{id}/search?q=` | Full-text search over the collection's indexed fields. Accepts `q`, `limit`, `page`, `per_page`, `expand`; returns `{ items, total }`. |
| `GET` | `/collections/{id}/instant-search?q=` | Ranked suggestions for typeahead. Returns a flat array of `{ id, score, snippet }`. |

Both are powered by Tantivy and honour the collection's access policies. Scoring favours exact
term matches (×10) over prefix matches (×2); fuzzy matching at edit distance 1 applies only to
tokens of four or more characters.

## Vector Search

| Method | Endpoint | Body |
| :--- | :--- | :--- |
| `POST` | `/collections/{id}/search-vector-with-vector` | `{ "field": "...", "vector": [0.1, ...], "limit": 10, "expand": "author" }` |
| `POST` | `/collections/{id}/search-vector-with-text` | `{ "query_text": "...", "limit": 10, "expand": "author" }` |
| `POST` | `/collections/{id}/search-image-vector-with-image` | `{ "image_data": "data:image/png;base64,...", "limit": 10 }` |
| `POST` | `/collections/{id}/search-image-vector-with-text` | `{ "query_text": "...", "limit": 10 }` |
| `GET` | `/collections/{id}/get-vector/{record_id}` | — returns the stored vectors for one record. |

Results are ordered by cosine distance, nearest first. Text and image queries are embedded
locally, so no external API key is involved.

## Webhooks and Scripts

| Method | Endpoint | Description |
| :--- | :--- | :--- |
| `ANY` | `/webhook/{script_name}` | Invoke a script by name with the incoming request. |
| `ANY` | `/webhook/{script_name}/{*subpath}` | Same, plus a trailing path the script can read. |
| `ANY` | `/run/{script_name}[/{*subpath}]` | Alias of `/webhook/…`, kept for older integrations. |

Every method routes to the script, so one hook can serve a `POST` from Stripe and a `GET`
from a browser. ApexKit seeds a single built-in script, `apexkit-docs`, which searches the
documentation embedded in the binary: `GET` returns usage text, `POST {query, limit?}` returns
ranked pages. See [Documentation Search](../reference/docs-search.md) and
[Edge Functions](../guides/edge-functions.md).

## Relations

| Method | Endpoint | Description |
| :--- | :--- | :--- |
| `POST` | `/collections/{id}/records/{record_id}/relations` | Attach a relation from this record. |
| `DELETE` | `/collections/{id}/records/{record_id}/relations` | Remove a relation from this record. |

## Storage

| Method | Endpoint | Description |
| :--- | :--- | :--- |
| `POST` | `/storage/upload` | Multipart upload; returns the stored file metadata. |
| `GET` | `/storage/file/{path}` | Serve a stored file. Images accept `thumb=300x200`, `format=avif\|webp\|jpeg`, `quality=1-100` and `blur=<sigma>`; transformed responses carry an `ETag` and answer `304` on revalidation. |
| `GET` | `/storage/files` | List files. |
| `GET`, `DELETE` | `/storage/files/{id}` | Fetch or delete one file by its record id. |
| `GET` | `/storage/files/opengraph` | Generate an OpenGraph image from query parameters. |
| `POST`, `PATCH`, `HEAD`, `DELETE` | `/storage/upload/tus[/{upload_id}]` | Tus 1.0.0 resumable uploads. |
| `POST` | `/admin/storage/test` | Probe the configured S3 credentials. |

See [File Storage](../guides/file-storage.md) for keys, folders and overwrite behaviour.

## System & Documentation Endpoints

These live on the root router (no `/api/v1` prefix) and need no collection.

| Method | Endpoint | Description |
| :--- | :--- | :--- |
| `GET` | `/healthz` | Liveness probe: `OK` once the listener is up, no database check. |
| `GET` | `/version` | Versions of the root, API, core and vector components. |
| `GET` | `/metrics` | Prometheus metrics in text exposition format; `501` when the recorder is not initialized. |
| `GET` | `/openapi.json` | Interactive Scalar API reference. |
| `GET` | `/scalar-openapi.json` | Raw OpenAPI 3 JSON, for Postman, codegen or AI agents. |

Tenants and sandboxes publish the same pair on their own prefix, so each scope documents
exactly the API it exposes:

- `/tenant/{tenant_id}/openapi.json` and `/tenant/{tenant_id}/scalar-openapi.json`
- `/sandbox/{session_id}/openapi.json` and `/sandbox/{session_id}/scalar-openapi.json`

## Error Handling
ApexKit returns standard HTTP status codes:
- `200 OK`: Success.
- `201 Created`: Successfully created a record.
- `400 Bad Request`: Validation or syntax error.
- `401 Unauthorized`: Missing or invalid token.
- `403 Forbidden`: Policy violation.
- `404 Not Found`: Record or collection doesn't exist.
- `500 Internal Error`: Something went wrong on the server.
