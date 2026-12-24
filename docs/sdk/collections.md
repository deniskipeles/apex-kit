# Collections & Records

`apex.collection(idOrName)` returns a handle bound to one collection. Every method on it talks
to `/api/v1/collections/{id}/...` (or the tenant/sandbox equivalent — see
[README.md](README.md#url-layout)). Collection ids and names are interchangeable everywhere.

```ts
const posts = apex.collection('posts');
```

| Method | Endpoint | Returns |
| --- | --- | --- |
| `list(options?)` | `GET /collections/{id}/records` | `ListResult<TypedRecord>` |
| `create(data)` | `POST /collections/{id}/records` | `TypedRecord` |
| `get(recordId, { expand? })` | `GET /collections/{id}/records/{recordId}` | `TypedRecord` |
| `update(recordId, data)` | `PUT /collections/{id}/records/{recordId}` | `TypedRecord` |
| `patch(recordId, data)` | `PATCH /collections/{id}/records/{recordId}` | `TypedRecord` |
| `delete(recordId)` | `DELETE /collections/{id}/records/{recordId}` | `null` |
| `searchRecordsWithOSE(q, options?)` | `GET /collections/{id}/search` | `ListResult<TypedRecord>` |
| `searchRecordsInstantlyWithOSE(q)` | `GET /collections/{id}/instant-search` | `InstantResult[]` |
| `searchRecordsWithSQLQueryEngine(query)` | `POST /collections/{id}/query` | `TypedRecord[]` |
| `searchVectorWithVector(field, vector, options?)` | `POST /collections/{id}/search-vector-with-vector` | `ListResult<TypedRecord & { _score }>` |
| `searchVectorWithText(text, options?)` | `POST /collections/{id}/search-vector-with-text` | `ListResult<TypedRecord & { _score }>` |
| `searchImageVectorWithImage(base64, limit?)` | `POST /collections/{id}/search-image-vector-with-image` | `(TypedRecord & { _score })[]` |
| `searchImageVectorWithText(text, limit?)` | `POST /collections/{id}/search-image-vector-with-text` | `(TypedRecord & { _score })[]` |
| `getVector(recordId)` | `GET /collections/{id}/get-vector/{recordId}` | `{ field_name, vector, model }[]` |
| `addRelation(originId, targetCollectionId, targetRecordId, relationName)` | `POST /collections/{id}/records/{originId}/relations` | raw response |
| `removeRelation(originId, targetCollectionId, targetRecordId, relationName)` | `DELETE /collections/{id}/records/{originId}/relations` | raw response |

## Listing records

```ts
const page = await posts.list({ page: 2, per_page: 25, sort: '-created' });
page.items;   // TypedRecord[]
page.total;   // total matching records
```

| `QueryOptions` | Type | Notes |
| --- | --- | --- |
| `page` | `number` | 1-based |
| `per_page` | `number` | Page size |
| `sort` | `string` | `created`, `-created`, `data.title`, ... |
| `filter` | `string \| Record<string, any>` | Objects are JSON-encoded for you |
| `expand` | `string` | Comma-separated relations to embed |
| `fields` | `string` | Comma-separated projection |

Filters use the REST filter grammar:

```ts
await posts.list({ filter: { status: 'published' } });
await posts.list({ filter: 'status = "published" && likes > 10' });
```

Anything you set must be permitted by the collection's read policy; a denied read throws
`ApexError` with `status: 403`.

## Create, read, update, delete

```ts
const record = await posts.create({ title: 'Hello', body: 'World' });
record.data.title;      // 'Hello'
record.id;              // server id
record.created;         // timestamp
record.updated;

const one = await posts.get(record.id, { expand: 'author' });

await posts.update(record.id, { title: 'Hello again' });
await posts.patch(record.id, { title: 'Hello once more' });
await posts.delete(record.id);          // resolves null
```

`update` and `patch` behave identically: top-level keys are **merged** into the stored data,
they do not replace the object. To clear a field, set it to `null` explicitly (if the schema
allows null). Both bump `updated` and run the collection's hooks and validation.

Writes always send `{ data: <your object> }`; validation errors surface as `ApexError` whose
`message` starts with `Schema Validation Failed:` and lists the offending fields.

## Full-text search (Tantivy / OSE)

```ts
const hits = await posts.searchRecordsWithOSE('rust websockets', { page: 1, per_page: 10 });
```

Query string goes in `q`; `limit`, `expand`, `page`, `per_page` are honoured by the server.
Matching is field-aware and ranked — the integration guide in
[../guides/database-collections.md](../guides/database-collections.md) has the scoring details.

### Autocomplete

```ts
const instant = await posts.searchRecordsInstantlyWithOSE('rus');
instant[0];   // { id, score, snippet: { ...record data } }
```

Lower-latency and returns raw hits rather than a paged envelope, so it suits type-ahead
dropdowns. Note that the record lives under `snippet`, not `data`.

## Query engine

`searchRecordsWithSQLQueryEngine(query)` posts the query object **as the body**; the server
injects `from` from the collection in the path, so you do not repeat it.

```ts
// v1 dialect: select / where / group_by / sort / limit / offset
const revenue = await apex.collection('orders').searchRecordsWithSQLQueryEngine({
  select: ['category', { fn: 'sum', field: 'total', as: 'revenue' }],
  where: { status: 'completed' },
  group_by: ['category'],
  sort: '-revenue',
  limit: 20,
});

// v2 dialect is detected from its own keys (queries, aggregate, having, window, expand, params)
const report = await apex.collection('orders').searchRecordsWithSQLQueryEngine({
  queries: [{ select: ['*'], where: { status: 'completed' } }],
  aggregate: [{ fn: 'avg', field: 'total', as: 'average' }],
});
```

Rules worth knowing:

- The first result is whatever the query returns — it is typed `TypedRecord[]`, so cast when
  projecting or aggregating.
- `@raw` fragments are rejected over REST (`403`); they only work inside server-side QuickJS
  scripts.
- The full grammar, including v2 keys and pipelines, is documented in
  [../guides/database-collections.md](../guides/database-collections.md).

## Vector search

Requires vector fields on the schema and a configured embedding model.

```ts
// Text -> embedding on the server
const byText = await posts.searchVectorWithText('how do websockets work', { per_page: 5 });
byText.items[0]._score;

// Raw coordinates
await posts.searchVectorWithVector('embedding', [0.12, -0.98, /* ... */], { per_page: 10 });

// Image queries (base64 data, no data: prefix needed)
await posts.searchImageVectorWithImage(base64Jpeg, 10);
await posts.searchImageVectorWithText('a red bicycle', 10);

// Read the stored vectors for one record
await posts.getVector(recordId);   // [{ field_name, vector: number[], model }]
```

`per_page` doubles as the vector `limit`, so set one or the other, not both. Image endpoints
take a plain `limit` argument and return a bare array.

## Graph relationships

Relations are declared in the collection schema (see
[../guides/database-collections.md](../guides/database-collections.md)) and read with
`expand`:

```ts
await posts.get(postId, { expand: 'author,comments' });
```

Creating and removing edges:

```ts
await posts.addRelation(postId, 'authors', authorId, 'author');
await posts.removeRelation(postId, 'authors', authorId, 'author');
```

Target collection and record ids are coerced to numbers before they are sent; the relation
name must already exist in the origin collection's schema.

## GraphQL

GraphQL is a method on the client, not on the collection handle:

```ts
const data = await apex.graphql(
  `query ($limit: Int) { posts(limit: $limit) { items { id data } } }`,
  { limit: 5 }
);
```

It posts to `{baseUrl}/graphql` (no `/api/v1`) and is only mounted on the root router; scoped
clients should use the REST surface. GraphQL errors throw `ApexError` with
`code: 'graphql_error'` and the `errors` array in `details`.

## Types

```ts
interface TypedRecord<TData = any, TExpand = any> {
  id: string;
  data: TData;
  expand?: TExpand;
  created: string;
  updated: string;
}

interface ListResult<T> {
  items: T[];
  total: number;
  page?: number;
  per_page?: number;
}

interface InstantResult {
  id: number;
  score: number;
  snippet: Record<string, any>;
}
```

See [types.md](types.md) for the rest.
