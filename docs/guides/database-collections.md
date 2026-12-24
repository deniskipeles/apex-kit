# Database and Collections

ApexKit uses a schema-driven approach to data management. This guide covers how to define, manage, and query your data.

## Collections Overview

A **Collection** is a named group of records that share one schema. Every collection is the
same kind of object: a table with a JSON schema, a policy set and its own REST, GraphQL and
realtime surface. Users are records too, in the collections the auth layer manages.

## Schema Fields

`schema.fields` maps a field name to a definition. `type` is one of the values below
(`crates/apexkit-core/src/database/models/schema.rs::FieldType`); unknown values are rejected
when the collection is created.

| `type` | Stored as | Type-specific options |
| :--- | :--- | :--- |
| `string` | short text | `min_length`, `max_length`, `pattern` |
| `text` | long text | `min_length`, `max_length`, `pattern`, `vectorize` |
| `number` | integer or float | `min`, `max` |
| `boolean` | `true` / `false` | — |
| `email` | text, validated as an address | `min_length`, `max_length` |
| `url` | text, validated as a URL | `min_length`, `max_length` |
| `date` | ISO 8601 string | — |
| `select` | string constrained to `options` | `options` |
| `json` | arbitrary object or array | — |
| `file` | stored file reference | `mime_types`, `max_size` |
| `blob` | base64 payload | `mime_types`, `max_size` |
| `relation` | record id in another collection | `relation_to` |
| `owner` | user id, filled automatically | `relation_to`, `auto` |
| `vector` | array of floats | `dimension`, `vectorize` |
| `geopoint` | `{ "lat": 40.7, "lng": -74.0 }` | — |

Every definition also accepts `required`, `default`, `unique`, `position` and `uid`. Two
index flags decide what the engine can do with the field:

- `ose_indexed` — Tantivy full-text index, used by `/search` and `/instant-search`.
- `sql_indexed` — B-tree index in `data.db`, used for filtering and sorting.

Set `vectorize: true` on a `text` field to have ApexKit embed its content automatically; see
[AI Features](ai-features.md).

## Managing Collections

You can manage collections via the **Admin Dashboard** or the **CLI**.

### Via Dashboard
1. Navigate to **Collections**.
2. Click **New Collection**.
3. Define your fields and their constraints (e.g., `unique`, `required`).

### Schema Constraints
- **Required**: The field must be present in every record.
- **Unique**: No two records can have the same value for this field.
- **Default Value**: Automatically populated if not provided.

## Querying Data

ApexKit provides a powerful query engine that supports filtering, sorting, and relational expansion.

### Basic List
```javascript
const posts = await apex.collection('posts').list({
    page: 1,
    per_page: 20,
    sort: '-created' // Descending by creation date
});
```

### Filtering
Filters use a JSON-based syntax or a simple string format.
```javascript
const filtered = await apex.collection('posts').list({
    filter: { status: 'published' }
});
```

### Relational Expansion
If you have a `Relation` field (e.g., `author` linking to `users`), you can expand it in a single request.
```javascript
const posts = await apex.collection('posts').list({
    expand: 'author'
});
// result.items[0].expand.author will contain the user record
```

## Advanced SQL Queries
For complex use cases, ApexKit allows structured queries that resemble SQL but are safe and performant.
```javascript
const stats = await apex.collection('sales').searchRecordsWithSQLQueryEngine({
    select: [
        { fn: 'sum', field: 'amount', as: 'total_revenue' },
        'category'
    ],
    group_by: ['category']
});
```

## Vector Search
If a field is marked as `Vector`, you can perform semantic search.
```javascript
const similar = await apex.collection('articles').searchVectorWithText('AI in healthcare', { per_page: 5 });
```
This uses the embedded AI engine to find records based on meaning rather than keyword matching.
