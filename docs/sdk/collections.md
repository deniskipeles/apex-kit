# Collections & Records SDK Reference

The `apex.collection(id)` namespace provides full CRUD access, advanced SQL analytical queries, Tantivy full-text search, multimodal AI vector search, and relational graph edge operations for any collection.

## Method Signatures

- `collection(id).list(options?)`
- `collection(id).get(recordId, options?)`
- `collection(id).create(data)`
- `collection(id).update(recordId, data)`
- `collection(id).patch(recordId, data)`
- `collection(id).delete(recordId)`
- `collection(id).searchRecordsWithSQLQueryEngine(query)`
- `collection(id).searchRecordsWithOSE(query, options?)`
- `collection(id).searchRecordsInstantlyWithOSE(query)`
- `collection(id).searchVectorWithVector(field, vector, options?)`
- `collection(id).searchVectorWithText(queryText, options?)`
- `collection(id).searchImageVectorWithImage(imageData, limit?)`
- `collection(id).searchImageVectorWithText(queryText, limit?)`
- `collection(id).getVector(recordId)`
- `collection(id).addRelation(originRecordId, targetCollectionId, targetRecordId, relationName)`
- `collection(id).removeRelation(originRecordId, targetCollectionId, targetRecordId, relationName)`

---

## 1. Listing Records

List and filter records with sorting, pagination, and multi-level relational joins.

```typescript
const result = await apex.collection('posts').list({
    page: 1,
    per_page: 20,
    sort: '-created', // Newest first
    filter: {
        "status": "published",
        "category": { "$in": ["tech", "news"] }
    },
    expand: 'author_id,comments(5,0).user_id' // Join relations + nested expansion
});

console.log(`Fetched ${result.items.length} of ${result.total} posts.`);
```

### `QueryOptions` Specification:
- `page`: Page index starting at 1.
- `per_page`: Number of elements to return (max 100).
- `sort`: Sort attributes. Prefix with `-` for descending order (e.g. `"-created"`, `"title"`).
- `filter`: URL-encoded string or MongoDB-style JSON filter object.
- `expand`: Comma-separated fields to expand (resolves linked relations automatically).
- `fields`: Comma-separated list of attributes to return, pruning payload size.

---

## 2. CRUD Operations

```typescript
// Create
const record = await apex.collection('posts').create({
    title: "New Post",
    content: "Content..."
});

// Update (Full Replace - PUT)
await apex.collection('posts').update(record.id, {
    title: "Updated Title",
    content: "Updated Content...",
    status: "draft"
});

// Patch (Partial Update - PATCH)
await apex.collection('posts').patch(record.id, {
    status: "published"
});

// Get a Single Record
const post = await apex.collection('posts').get(record.id, { expand: 'author_id' });

// Delete
await apex.collection('posts').delete(record.id);
```

---

## 3. Full-Text Search (Tantivy / OSE)

To use full-text search, fields must have `ose_indexed: true` enabled in their collection schema definition.

### Standard Full-Text Search
```typescript
const searchResults = await apex.collection('posts').searchRecordsWithOSE("tech tutorial", {
    page: 1,
    per_page: 10
});
```

### Autocomplete Instant Search
Fuzzy, low-latency search optimized for autocomplete search bars:
```typescript
const hits = await apex.collection('products').searchRecordsInstantlyWithOSE("iphne");
// Returns: [{ id: 1, score: 2.1, snippet: { name: "<b>iPhone</b> 15" } }]
```

### How matching works

Each whitespace-separated token is matched several ways against every indexed text field,
and the per-field clauses are combined with `OR` (a record matching any token is returned,
ranked by score):

1. **Exact term** — highest boost, so typing `app` ranks the word `app` above `apple`.
2. **Prefix** — `runn` finds `running`, which is what makes search-as-you-type work.
3. **Fuzzy** — edit distance 1 for tokens of four or more characters, so `iphne` finds
   `iphone`.
4. **Stem** — the query token is run through the same `en_stem` analyzer used at index time,
   so `running`, `runs` and `run` all reach the stored term `run`.
Numeric tokens also match numeric fields exactly (`"42"` finds `views: 42`).

Writes are visible to search immediately: indexing a record commits and reloads the reader
before the call returns, so a create followed by a search never misses the new document.

---

## 4. Multimodal Vector Search (AI)

Search collection records by semantic meaning using high-dimensional vector embeddings.

### Search with Query Text (Converts Text to Embeddings on the fly)
```typescript
const matches = await apex.collection('docs').searchVectorWithText("How to configure S3?", {
    per_page: 5
});
```

### Search with raw Coordinates Vector
```typescript
const rawVector = [0.12, -0.45, 0.88, ...];
const matches = await apex.collection('docs').searchVectorWithVector('content_vector', rawVector, {
    per_page: 5
});
```

### Vision/Image Search with Base64 Image
```typescript
const base64Image = "data:image/png;base64,...";
const matches = await apex.collection('products').searchImageVectorWithImage(base64Image, 10);
```

### Vision/Image Search with Description Text
```typescript
const matches = await apex.collection('products').searchImageVectorWithText("red leather jacket", 10);
```

### Retrieve Record Vectors Coordinates
```typescript
const vectors = await apex.collection('docs').getVector(record.id);
// Returns: [{ field_name: "content", vector: [...], model: "bge-small" }]
```

---

## 5. GraphQL Queries & Mutations

Every environment generates a fully-compliant dynamic GraphQL Schema automatically.

```typescript
const query = `
  query GetProfile($id: ID!) {
    users(where: { id: $id }) {
      items {
        email
        posts {
          title
        }
      }
    }
  }
`;

const response = await apex.graphql(query, { id: "10" });
```

---

## 6. Graph Relationships

Add and remove directional tags or multi-directional links connecting arbitrary collection records.

```typescript
// Add relation
await apex.collection('posts').addRelation(
    postId,
    'tags',
    tagId,
    'post_tags'
);

// Remove relation
await apex.collection('posts').removeRelation(
    postId,
    'tags',
    tagId,
    'post_tags'
);
```

---

## 7. SQL Analytical Query Engine

Execute advanced analytical aggregation queries over collection data.

```typescript
const result = await apex.collection('sales').searchRecordsWithSQLQueryEngine({
    "select": [
        "category",
        { "fn": "sum", "field": "total", "as": "revenue" }
    ],
    "where": { "status": "completed" },
    "group_by": ["category"]
});
```