# Query Engine v2

ApexQuery v2 is a typed, compiled query dialect. You describe what you want as JSON and the
engine compiles it into a single parameterised SQLite statement: CTEs (including recursive),
relation expands, grouping and aggregates, window functions, correlated subqueries and set
operations.

Everything in this guide works on the same endpoint as the original dialect, so you can adopt
it one query at a time.

- [Choosing a dialect](#choosing-a-dialect)
- [Endpoints and responses](#endpoints-and-responses)
- [Query anatomy](#query-anatomy)
- [Sources](#sources)
- [Projection](#projection)
- [Field paths](#field-paths)
- [Filtering](#filtering)
- [Grouping and aggregates](#grouping-and-aggregates)
- [Window functions](#window-functions)
- [Ordering and paging](#ordering-and-paging)
- [CTEs and set operations](#ctes-and-set-operations)
- [Expanding relations](#expanding-relations)
- [Expressions](#expressions)
- [Parameters](#parameters)
- [Security](#security)
- [Limits and errors](#limits-and-errors)
- [Recipes](#recipes)
- [Migrating from v1](#migrating-from-v1)
- [From server-side scripts](#from-server-side-scripts)

## Choosing a dialect

`POST /api/v1/query` always runs v2. `POST /api/v1/collections/{id}/query` accepts both and
picks the dialect from the payload, so existing callers keep working:

| Payload contains | Dialect |
| :--- | :--- |
| `collection`, `params`, `queries`, `expand`, `aggregate`, `having`, `window`, `distinct`, `groupBy`, `group_by`, `orderBy`, `order_by`, or `filter` | v2 |
| `from` or `select` given as an object instead of a string or array | v2 |
| Anything else (for example `{"select": ["*"], "limit": 10}`) | v1 |

`filter` is a v2 marker. Any payload that filters through the per-collection endpoint is
compiled by v2, which is why v1 payloads are deliberately kept to the shapes both dialects
agree on. [Migrating from v1](#migrating-from-v1) lists the differences that matter.

## Endpoints and responses

| Method | Path | Notes |
| :--- | :--- | :--- |
| `POST` | `/api/v1/query` | General endpoint. Name the source with `collection`. |
| `POST` | `/api/v1/collections/{id}/query` | `{id}` is the collection id or name; it becomes the source when the payload names none. |
| `POST` | `/tenant/{tenant_id}/api/v1/query` | Same surface, scoped to the tenant database. |
| `POST` | `/sandbox/{session_id}/api/v1/query` | Same surface, scoped to a sandbox. |

The response is a bare JSON array of row objects — not the `{ items, total }` envelope used by
list endpoints. Run a second query with an `aggregate` if you need a count.

```bash
curl -s localhost:5000/api/v1/query \
  -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{
        "collection": "posts",
        "filter": { "status": "published" },
        "orderBy": "-created",
        "limit": 2
      }'
```

```json
[
  {
    "id": 12,
    "data": { "title": "Compilers, not ORMs", "status": "published", "views": 210 },
    "created": 1766300000,
    "updated": 1766300000
  },
  {
    "id": 9,
    "data": { "title": "Typed queries", "status": "published", "views": 88 },
    "created": 1766290000,
    "updated": 1766290000
  }
]
```

Requests need the same token as any other data route. A payload is capped at 128 KiB
(131 072 bytes); larger bodies are rejected before parsing.

## Query anatomy

Every field is optional except the source.

| Field | Type | Purpose |
| :--- | :--- | :--- |
| `collection` (alias `from`) | string or object | Source: a collection name, `{"@ref": cte}`, or `{"@values": [[...]]}`. |
| `system` | boolean | Read a system table instead of a collection. Admin only. |
| `queries` | object | Named CTEs, referenced later as `{"@ref": name}`. |
| `params` | object | Named values for `{"@param": name}`, with `@now`/`@interval` helpers. |
| `select` | array or object | Projection. Empty means the default columns. |
| `filter` | object | Row filter, see [Filtering](#filtering). |
| `expand` | object | Relation joins and correlated subqueries. |
| `groupBy` (alias `group_by`) | array | Group keys: `"status"` or `{"expr": ..., "as": "name"}`. |
| `aggregate` | object | `{"alias": {"$sum": "views"}}` and friends. |
| `having` | object | Filter over group keys and aggregate aliases. |
| `window` | object | Window functions computed after the projection. |
| `distinct` | boolean | `SELECT DISTINCT` over the projection. |
| `orderBy` (alias `sort`, `order_by`) | string or array | `"-created,title"` or `[{"views": "desc"}]`. |
| `limit`, `offset` | number | Paging. `limit` is capped at 10 000. |
| `pipeline` | array | Legacy post-processing steps, see [pipeline](#pipeline-steps). |

CamelCase is canonical; snake_case is accepted for `group_by`, `order_by`, `partition_by`,
`union_all` and `from`. Unknown fields are ignored, so a misspelled key is silently dropped —
check the response shape rather than trusting a 200.

## Sources

### A collection

```json
{ "collection": "posts", "limit": 1 }
```

`collection` takes the collection *name*. The id is resolved server-side, and the row-level
security predicate of that collection is compiled into the statement.

### A CTE

```json
{
  "queries": {
    "recent": { "collection": "posts", "filter": { "views": { "$gt": 10 } }, "select": ["id", "title"] }
  },
  "collection": { "@ref": "recent" },
  "orderBy": "-id",
  "limit": 20
}
```

### Literal rows

`@values` builds a table from JSON so you can join or unpivot constants. Columns are named
`column1` … `columnN`; every row must have the same width.

```json
{
  "queries": {
    "wanted": { "from": { "@values": [["draft"], ["published"]] } }
  },
  "collection": "posts",
  "select": ["id", "status"],
  "filter": { "status": { "$in": { "@ref": "wanted" } } }
}
```

Membership against a `@ref` compares the CTE's first column, so keep the compared values in
`column1` or project them first. `@values` is the only source with no schema, so it has no
numeric fields and no RLS predicate.

### System tables

`"system": true` reads an internal table instead of a collection:

```json
{
  "system": true,
  "collection": "_audit_logs",
  "select": ["id", "action", "created"],
  "orderBy": "-created",
  "limit": 50
}
```

System reads require an admin token (`403` otherwise) and only work against the allow-list
(`collections`, `_tenants`, `_audit_logs`, `_storage_files`, `_system_logs`, `_relations`,
`_relation_fields`, `_templates`, `_plugins`, `_scripts`, `_api_keys_v2`, `_ai_actions`,
`_ai_sessions`, `_applied_indexes`). Authentication tables (`users`, `auth_tokens`,
`auth_identities`) and SQLite internals are never queryable, whatever the token.

## Projection

### Default columns

Leaving `select` empty projects `id`, `data`, `created` and `updated`. `data` is returned as
an object, not as a string.

```json
{ "collection": "posts", "limit": 1 }
```

### A list of fields

```json
{ "collection": "posts", "select": ["id", "title", "views"], "orderBy": "-views", "limit": 5 }
```

```json
[{ "id": 3, "title": "Post 3", "views": 3 }]
```

Each entry is aliased to its last path segment: `author.name` produces a column called `name`.
Two fields with the same leaf name collide, so alias them explicitly with the object form.

`"*"` expands to the default columns inside a list: `"select": ["*", "title"]`. To mix a star
with computed columns, add the named expressions separately with the object form.

### Named expressions

```json
{
  "collection": "posts",
  "select": {
    "id": "id",
    "title": "title",
    "slug": { "@fn": { "name": "lower", "args": ["slug"] } },
    "size": { "@case": { "cases": [{ "when": { "$gt": ["views", 100] }, "then": "hot" }], "else": "cold" } }
  },
  "limit": 3
}
```

In the object form a string value is a field reference; anything else is an
[expression](#expressions). Keys must be valid identifiers (`[A-Za-z_][A-Za-z0-9_]*`).

## Field paths

| Path | Resolves to |
| :--- | :--- |
| `id`, `created`, `updated` | Real columns on the row. |
| `title` | `json_extract(data, '$.title')`. |
| `meta.author` | `json_extract(data, '$.meta.author')` — dotted paths walk into nested JSON. |
| `author.name` | A field on the expanded relation `author`, when `author` is declared in `expand`. |
| `@json:title` | Forces JSON access, even if a relation is called `title`. |

Each segment must be a valid identifier, so `$.title`, `tags[0]` and `a-b` are rejected with
`400`. Field values are compared and sorted through partial expression indexes, so filtering
on `views` uses the index the schema declares for it.

`data` is not addressable as a field: `select: ["data"]` looks for a *field* called `data`
inside the JSON and returns `null`. Use `"*"` (or the default projection) to get the object.

## Filtering

A filter is a JSON object. Keys are fields, values are either a literal (equality) or an
operator object.

```json
{
  "collection": "posts",
  "filter": {
    "$or": [
      { "status": "published" },
      { "status": "scheduled", "created": { "$gte": 1766000000 } }
    ],
    "views": { "$gt": 10 }
  }
}
```

`$and` and `$or` take an array of conditions. Several operators on one field are ANDed:

```json
{ "collection": "posts", "filter": { "views": { "$gt": 10, "$lt": 100 } } }
```

A nested object whose keys do not all start with `$` is compared as a whole JSON value, which
is brittle because key order matters. Use a dotted path (`"meta.author": "Ada"`) instead.

### Operators

| Operator | Example | Compiles to |
| :--- | :--- | :--- |
| equality | `{"status": "draft"}` | `=` with type coercion (see below) |
| `$eq`, `$neq` (`$ne`) | `{"status": {"$neq": "draft"}}` | `=` / `NOT (...)` |
| `$gt`, `$gte`, `$lt`, `$lte` | `{"views": {"$gte": 100}}` | `>` `>=` `<` `<=` |
| `$in`, `$nin` | `{"status": {"$in": ["a", "b"]}}` | `IN (...)` / `NOT IN (...)` |
| `$between` | `{"views": {"$between": [10, 20]}}` | `BETWEEN` (inclusive, exactly two bounds) |
| `$like` | `{"title": {"$like": "Post%"}}` | `LIKE` |
| `$contains` | `{"title": {"$contains": "Post"}}` | `LIKE '%Post%'` |
| `$null` | `{"author": {"$null": true}}` | `IS NULL` (`false` gives `IS NOT NULL`) |
| `$notNull` | `{"author": {"$notNull": true}}` | `IS NOT NULL` |
| `$anyIn`, `$allIn`, `$noneIn` | `{"tags": {"$anyIn": ["rust", "sqlite"]}}` | Array field membership |
| `$in` / `$nin` with `@ref` or `@get` | `{"id": {"$nin": {"@ref": "high"}}}` | Membership against a CTE or subquery |
| `$expr` | `{"$expr": {"$gt": ["views", {"$mul": ["likes", 2]}]}}` | Arbitrary boolean expression |

`$eq` and `$neq` compare loosely on purpose: the compiled predicate matches on the raw value,
on the text form and on the integer form, so `{"views": 3}` matches a record stored as `"3"`.
`$neq` is the negation of that, which means rows where the field is `null` do not match — use
`$null` / `$notNull` to test for absence.

`$in` with a `@ref` (CTE) or `@get` (subquery) is a real subquery. The negative form compiles
to `NOT EXISTS`, never `NOT IN`, so a single `NULL` in the subquery cannot swallow the whole
result set.

`$anyIn` matches when at least one array element is in the list, `$allIn` when every listed
value is present, `$noneIn` when none of them is.

### Field-to-field comparisons

A string inside an operator object is a field reference, so two fields can be compared:

```json
{ "collection": "posts", "filter": { "updated": { "$gt": "created" } } }
```

Wrap a value in `{"@literal": ...}` when a string must be treated as data.

## Grouping and aggregates

`groupBy` keys become the leading output columns, and `aggregate` adds one column per alias.
Both accept the plain form.

```json
{
  "collection": "posts",
  "groupBy": ["status"],
  "aggregate": {
    "rows": { "$count": "id" },
    "views": { "$sum": "views" },
    "avg_views": { "$avg": "views" },
    "best": { "$max": "views" }
  },
  "having": { "rows": { "$gt": 1 } },
  "orderBy": "-rows"
}
```

```json
[
  { "status": "published", "rows": 2, "views": 6.0, "avg_views": 3.0, "best": 4.0 },
  { "status": "draft", "rows": 1, "views": 0.0, "avg_views": 0.0, "best": 0.0 }
]
```

| Aggregate | Notes |
| :--- | :--- |
| `$count` | Counts non-null values of the given field; use `id` for a row count. |
| `$countDistinct` | `COUNT(DISTINCT ...)`. |
| `$sum`, `$avg`, `$min`, `$max` | Cast to `REAL` first, so numeric strings aggregate correctly. |

Computed group keys keep their own name:

```json
{
  "collection": "posts",
  "groupBy": [{ "expr": { "@fn": { "name": "date_trunc", "args": ["month", "created"] } }, "as": "month" }],
  "aggregate": { "rows": { "$count": "id" } },
  "orderBy": "month"
}
```

`having` runs after aggregation and can reference group keys and aggregate aliases. When a
`select` is present alongside `groupBy`, the select list is the projection and the group keys
only drive `GROUP BY`.

## Window functions

`window` computes values across the rows the query already selected. Each entry is named and
appended to the projection, and later stages of the same query can read it. `having` cannot:
it runs before the windows, so rank-then-filter needs a CTE.

```json
{
  "collection": "posts",
  "select": ["id", "title", "status", "views"],
  "window": {
    "rank_in_status": { "fn": "rank", "partitionBy": ["status"], "orderBy": [{ "views": "desc" }] },
    "running": { "fn": "sum", "field": "views", "orderBy": [{ "created": "asc" }] }
  },
  "orderBy": "status,rank_in_status",
  "limit": 20
}
```

| `fn` | Shape |
| :--- | :--- |
| `row_number`, `rank`, `dense_rank` | `partitionBy`, `orderBy` |
| `sum`, `avg`, `min`, `max`, `count` | `field`, `partitionBy`, `orderBy`, optional `frame` |
| `lag`, `lead`, `first_value`, `last_value` | `field`, `partitionBy`, `orderBy` |
| `custom` | `expr`, evaluated after the other windows so it can read them |

`frame` is `{"preceding": n, "following": n}` and applies to the aggregate functions.
`custom` windows are compiled in a second pass over the window output, which is what lets
`{"fn": "custom", "expr": {"$sub": ["total", "prev_month"]}}` read other windows.

Because filters run before windows, filtering on a window result needs a CTE — see
[top N per group](#top-n-per-group).

## Ordering and paging

```json
{ "collection": "posts", "orderBy": "status,-created", "limit": 50, "offset": 100 }
```

- Compact form: comma separated, `-` for descending, `+` or nothing for ascending.
- Explicit form: `[{"views": "desc"}, {"created": "asc"}]`, one key per entry.
- Ordering applies to the projected columns, so aliases and aggregate names work.
- `limit` is capped at 10 000. When a query sorts or pages but sets no `limit`, the engine
  adds `LIMIT 10000`; a query with neither an `orderBy` nor a `limit` is returned in full, so
  always send a `limit`.

## CTEs and set operations

`queries` defines named CTEs. They may reference each other in any order — the compiler sorts
them and rejects cycles (`400`). Up to 32 are allowed.

```json
{
  "queries": {
    "published": { "collection": "posts", "filter": { "status": "published" }, "select": ["id", "title", "views"] },
    "popular": { "collection": { "@ref": "published" }, "filter": { "views": { "$gte": 10 } }, "select": ["id", "title"] }
  },
  "collection": { "@ref": "popular" },
  "orderBy": "-id",
  "limit": 10
}
```

A CTE may also combine branches:

```json
{
  "queries": {
    "feed": {
      "@unionAll": {
        "branches": [
          { "collection": "posts", "select": ["id", "title", "created"] },
          { "collection": "pages", "select": ["id", "title", "created"] }
        ]
      }
    }
  },
  "collection": { "@ref": "feed" },
  "orderBy": "-created",
  "limit": 50
}
```

`@union` deduplicates, `@intersect` and `@except` do what they say. Every branch must project
the same columns; the first branch decides the names.

### Recursive CTEs

`@recursive` walks a parent/child chain. `base` is an ordinary query that projects the columns
you want, and `step` names the *table* to read in `collection` and the CTE in `join.collection`.
`join.on` maps a field on the table to a value from the CTE, which is how the recursion
advances.

```json
{
  "queries": {
    "org": {
      "@recursive": {
        "base": {
          "collection": "employees",
          "filter": { "manager": { "$null": true } },
          "select": ["id", "name", "manager"]
        },
        "step": {
          "collection": "employees",
          "select": ["id", "name", "manager"],
          "join": { "collection": "org", "on": { "manager": { "$ref": "org.id" } } }
        },
        "unionAll": true
      }
    }
  },
  "collection": { "@ref": "org" },
  "select": ["id", "name", "manager"]
}
```

Rules worth knowing:

- The base cannot sort, limit or use `DISTINCT` — SQLite rejects those on a compound arm.
- The step must project the same column names as the base, in the same order.
- `unionAll: true` keeps duplicates and loops forever on cyclic data; the default (`false`)
  deduplicates as it walks, which also terminates on cycles.

## Expanding relations

`expand` adds related records to the query. The name you choose is the relation name on the
collection, the child collection name for a reverse relation, or any name you like for a
`@lateral` subquery.

### To-many

A reverse or many-relation expand appends a JSON array column under the expand name, with
`[]` when nothing matches.

```json
{
  "collection": "posts",
  "select": ["id", "title"],
  "expand": {
    "comments": {
      "select": { "body": "body", "score": "score" },
      "filter": { "score": { "$gte": 1 } }
    }
  },
  "limit": 10
}
```

```json
[{ "id": 1, "title": "Hello", "comments": [{ "id": 4, "data": { "body": "Nice" }, "created": 1766300000, "updated": 1766300000, "body": "Nice", "score": 2 }] }]
```

Each element always carries `id`, `data`, `created` and `updated`; `select` adds flattened
fields under the names you give. The relation's own RLS predicate is applied to the joined
collection.

### To-one

A forward to-one expand joins the target row. Nothing is projected automatically — read the
fields you need as `relation.field`.

```json
{
  "collection": "posts",
  "expand": { "author": {} },
  "select": ["id", "title", "author.name", "author.email"],
  "filter": { "author.name": { "$contains": "Ada" } }
}
```

| Option | Effect |
| :--- | :--- |
| `required: true` | `INNER JOIN`; parents without a match disappear. Default is `LEFT JOIN`. |
| `select` | `{"output": "field"}` pairs, used by to-many expands to pick fields. |
| `filter` | Extra predicate on the joined collection (to-one only). |

A to-one expand can be filtered on, as shown above — the predicate is pushed into the join
condition. Sorting by a relation field needs it in the projection first: project
`author.name` and sort by the `name` alias.

### Lateral subqueries

`@lateral` runs a correlated query per row and appends its result as a JSON array. The
subquery must declare its `select`, and it can read the outer row with `$ref`.

```json
{
  "collection": "posts",
  "select": ["id", "title"],
  "expand": {
    "recent_comments": {
      "@lateral": {
        "collection": "comments",
        "select": ["id", "body"],
        "filter": { "post": { "$ref": "id" } },
        "orderBy": "-created",
        "limit": 3
      }
    }
  },
  "limit": 5
}
```

## Expressions

Expressions are valid wherever a value is accepted in `select`, `aggregate`, `filter` values,
`window.expr` and `groupBy` keys.

| Form | Meaning |
| :--- | :--- |
| `"title"` | Field reference. |
| `{"@literal": 5}` | Literal, never a field reference. |
| `{"@col": "author.name"}` | Explicit field reference. |
| `{"@param": "since"}` | Named parameter from `params`. |
| `{"@ref": "other.id"}` | Field on another source in scope (a CTE or an expand). |
| `{"$ref": "id"}` | The enclosing row, inside a correlated subquery. |
| `{"@fn": {"name": "lower", "args": ["slug"]}}` | Function call. |
| `{"@case": {"cases": [...], "else": ...}}` | `CASE WHEN ... THEN ... END`. |
| `{"@cast": {"to": "integer", "value": "views"}}` | Type cast. |
| `{"@scalar": {...}}` / `{"@get": {...}}` | Correlated single-value subquery. |
| `{"@exists": {...}}` | `EXISTS` predicate. |
| `{"@raw": {"sql": "...", "params": []}}` | Server-side scripts only, see [Security](#security). |

### Functions

| Function | Arguments |
| :--- | :--- |
| `add`, `sub`, `mul`, `div`, `mod` | Two values. `div` returns `NULL` for a zero or null divisor. |
| `round` | `(value)` or `(value, digits)` |
| `abs`, `lower`, `upper`, `trim`, `length` | One value |
| `coalesce` | Two or more values |
| `nullif` | Two values |
| `substr` | `(text, start[, length])` |
| `strftime` | `(format, value)` — the format must be a literal |
| `date_trunc` | `(unit, value)` with `year`, `month`, `week`, `day` or `hour`; `week` currently truncates to the day |
| `count` | `COUNT(value)` over the whole block; prefer the `$count` aggregate |

Arithmetic and comparisons are also available as operators, which is what `@case` conditions
use: `{"$gt": ["views", 100]}`, `{"$add": ["a", "b"]}`, `{"$isNull": ["author"]}`,
`{"$and": [...]}`, `{"$or": [...]}`, `{"$not": [...]}`.

### Casts

`@cast` accepts `integer` (`int`, `bigint`), `real` (`float`, `double`), `text` (`string`),
`numeric` (`decimal`) and `blob`.

### Correlated subqueries

`@scalar` (also spelled `@get`) selects one value from another collection, filtered against
the current row:

```json
{
  "collection": "posts",
  "select": {
    "id": "id",
    "title": "title",
    "author_name": {
      "@scalar": { "collection": "authors", "field": "name", "filter": { "id": { "$ref": "author" } } }
    },
    "latest_comment": {
      "@get": {
        "collection": "comments",
        "field": "body",
        "filter": { "post": { "$ref": "id" } },
        "orderBy": "-created"
      }
    }
  },
  "limit": 5
}
```

`@exists` returns `1` or `0`:

```json
{
  "collection": "posts",
  "select": {
    "id": "id",
    "has_comments": { "@exists": { "collection": "comments", "filter": { "post": { "$ref": "id" } } } }
  },
  "filter": { "id": { "$in": { "@get": { "collection": "comments", "field": "post" } } } },
  "limit": 5
}
```

Inside a subquery the current row is `$ref`; `@ref` resolves in the subquery's own scope.

## Parameters

`params` declares named values once and reuses them through `{"@param": "name"}`. Two helpers
make time-window queries readable:

| Helper | Resolves to |
| :--- | :--- |
| `{"@now": true}` | The current UTC time, RFC 3339. |
| `{"@interval": {"unit": "day", "amount": -7}}` | The anchor (default: now) shifted by the amount. |
| `{"@interval": {"unit": "month", "amount": -1, "anchor": {"@now": true}}}` | Explicit anchor. |

Units are `year`, `month`, `week`, `day`, `hour`, `minute` and `second`; negative amounts move
backwards.

```json
{
  "params": { "since": { "@interval": { "unit": "day", "amount": -7 } } },
  "collection": "events",
  "filter": { "at": { "$gte": { "@param": "since" } } },
  "groupBy": [{ "expr": { "@fn": { "name": "date_trunc", "args": ["day", "at"] } }, "as": "day" }],
  "aggregate": { "hits": { "$count": "id" } },
  "orderBy": "day"
}
```

## Security

The query engine is a read path, and the guarantees hold for both dialects:

- **Row-level security is compiled in.** Every `FROM _records` in the statement — the source,
  joins, expands, CTE steps and subqueries — carries the collection's read policy. A policy
  that denies everything produces `1=0`, so a non-root read is masked (empty result) while a
  root read is refused with `403`. Only `TrustedScript` (server-side QuickJS) skips it.
- **`@raw` is script-only.** Sending it over HTTP returns `403` before compilation. Server-side
  QuickJS gets it through a different entry point, and even there the statement must be
  read-only.
- **System tables need an admin token**, and the allow-list is checked against a lowercased
  name so casing cannot smuggle a forbidden table in.
- **Identifiers are validated** rather than escaped: every field, alias and group name must
  match `[A-Za-z_][A-Za-z0-9_]*`, and values are always bound as parameters.
- **The payload is size-capped** at 128 KiB and CTE depth at 32.

The execution mode is not part of the payload. It is chosen by the Rust caller
(`HttpApi`, `PolicySubquery` or `TrustedScript`), so no combination of JSON fields can turn
RLS or `@raw` on.

## Limits and errors

| Limit | Value |
| :--- | :--- |
| Payload size | 131 072 bytes |
| CTEs per query | 32 |
| `limit` | 10 000 rows |
| Recursion | SQLite's own guard, plus `unionAll: false` deduplication |

Errors use the standard problem body and a machine-readable message:

```json
{ "error": "Bad Request", "message": "invalid identifier in 'a-b'", "details": null, "status": 400 }
```

| Status | When |
| :--- | :--- |
| `400` | Malformed payload, unknown collection, unknown CTE or param, unsupported operator, invalid identifier, recursive base with sort or limit. |
| `401` | No or expired token. |
| `403` | RLS denies a root read, `@raw` over HTTP, system table without an admin token, forbidden table. |
| `500` | A statement SQLite refused — treat it as a bug and report the payload. |

## Recipes

### Top N per group

Windows are computed after filtering, so rank in a CTE and filter outside it:

```json
{
  "queries": {
    "ranked": {
      "collection": "posts",
      "select": ["id", "title", "status", "views"],
      "window": {
        "rank": { "fn": "row_number", "partitionBy": ["status"], "orderBy": [{ "views": "desc" }] }
      }
    }
  },
  "collection": { "@ref": "ranked" },
  "filter": { "rank": { "$lte": 3 } },
  "orderBy": "status,rank",
  "limit": 100
}
```

### Count without fetching

```json
{ "collection": "posts", "aggregate": { "total": { "$count": "id" } } }
```

```json
[{ "total": 42 }]
```

### Day-over-day delta

```json
{
  "queries": {
    "daily": {
      "collection": "events",
      "groupBy": [{ "expr": { "@fn": { "name": "date_trunc", "args": ["day", "at"] } }, "as": "day" }],
      "aggregate": { "hits": { "$count": "id" } }
    },
    "with_prev": {
      "collection": { "@ref": "daily" },
      "select": ["day", "hits"],
      "window": { "prev": { "fn": "lag", "field": "hits", "orderBy": [{ "day": "asc" }] } }
    }
  },
  "collection": { "@ref": "with_prev" },
  "select": { "day": "day", "hits": "hits", "delta": { "$sub": ["hits", "prev"] } },
  "orderBy": "day"
}
```

### Rows that have no children

```json
{
  "collection": "posts",
  "select": ["id", "title"],
  "filter": { "id": { "$nin": { "@get": { "collection": "comments", "field": "post" } } } },
  "limit": 20
}
```

### Pivot with conditional aggregates

```json
{
  "collection": "orders",
  "groupBy": ["region"],
  "aggregate": {
    "paid": { "$sum": { "@case": { "cases": [{ "when": { "$eq": ["status", "paid"] }, "then": 1 }], "else": 0 } } },
    "open": { "$sum": { "@case": { "cases": [{ "when": { "$eq": ["status", "open"] }, "then": 1 }], "else": 0 } } }
  },
  "orderBy": "region"
}
```

### Pipeline steps

`pipeline` carries three v1 post-processing steps, applied to the result rows in order:

| Step | Shape |
| :--- | :--- |
| `cumulative` | `{"cumulative": {"field": "hits", "output_field": "running"}}` |
| `pivot` | `{"pivot": {"key": "region", "value": "amount", "agg": "sum"}}` (or `"count"`) |
| `map` | `{"map": {"expression": "..."}}` — accepted, not yet evaluated |

Prefer `aggregate` and `window` for new work; `pipeline` exists so v1 queries can migrate
incrementally.

## Migrating from v1

The per-collection endpoint still accepts v1 payloads, but anything containing `filter` is
compiled by v2. Most fields mean the same thing:

| v1 | v2 |
| :--- | :--- |
| `from` | `collection` (both accepted) |
| `sort` | `orderBy` (both accepted) |
| `group_by` | `groupBy` (both accepted) |
| `select: ["title"]` | Same |
| `select: [{"count": {"count": "*"}}]` | `aggregate: {"count": {"$count": "id"}}` |
| `pipeline` | Same |
| `limit`, `offset` | Same |

Two differences to check before you flip a payload:

- **`system: true` means something else.** In v1 it adds system fields to the projection; in v2
  it switches the source to a *system table*, so a collection name is rejected. Drop the flag —
  the default projection already includes `id`, `created` and `updated`.
- **Computed v1 selectors are not accepted.** An object inside a `select` array is a v2
  deserialisation error. Express it as an `aggregate` entry, or use the object form of
  `select`.

## From server-side scripts

QuickJS gets the same compiler through `$db.query`, which is the only caller allowed to use
`@raw`:

```javascript
// Current database
const hot = $db.query({
    collection: "posts",
    select: ["id", "title", "views"],
    filter: { views: { $gt: 100 } },
    orderBy: "-views",
    limit: 5
});

// Another database: the scope is "root", "tenant:<id>" or "sandbox:<id>"
const tenantTotal = $root.db.query("tenant:acme", {
    collection: "posts",
    aggregate: { total: { $count: "id" } }
});
```

`$db` always targets the database the script runs against. `$root.db` takes a database scope
first and falls back to the current scope without one — it does not take a collection name.

`@raw` is available there, but the statement must still be a read:

```javascript
const counted = $db.query({
    collection: "posts",
    select: { n: { "@raw": { sql: "SELECT COUNT(*) FROM _records WHERE _collection_id = ?", params: [1] } } }
});
```

Scripts run as the database itself: `TrustedScript` bypasses row-level security (a script sees
every row), reads system tables without an admin token, and is the only caller allowed to send
`@raw` — which still has to be a read-only statement. Parameter binding, identifier validation
and the payload limits behave exactly as they do over HTTP.
