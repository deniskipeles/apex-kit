# Documentation Search (`_docs`)

ApexKit embeds its own Markdown documentation into the binary and indexes it on
startup, so any tool — a dev assistant, a chatbot, a script — can search the docs
through the API without shipping a copy of the repository.

## The `_docs` collection

On boot the server syncs `<repo-root>/docs/**/*.md` into a reserved collection
named `_docs`:

| Field | Type | Notes |
| :--- | :--- | :--- |
| `file_path` | `string` | Path relative to `docs/`, unique, SQL-indexed |
| `title` | `string` | First `# Heading` in the file, else a humanized file name |
| `content` | `text` | Full Markdown, full-text indexed and vectorized |

The sync is idempotent and diff-based: unchanged files are skipped, changed files
are rewritten, and files removed from the binary are deleted. An embedding job is
queued only when the content changed or the active text model has no vector for
the record yet, so restarts do not re-embed the whole corpus.

Policies are `read: "public"`, `create/update/delete: "admin"`, which makes `_docs`
a read-only reference store for regular users and for tenant and sandbox scripts.

## The `apexkit-docs` webhook

The server seeds a script named `apexkit-docs`. Both paths below reach it:

```
GET  /api/v1/webhook/apexkit-docs
POST /api/v1/webhook/apexkit-docs
GET  /api/v1/run/apexkit-docs
POST /api/v1/run/apexkit-docs
```

`GET` returns a plain-text usage guide. `POST` takes a query and returns ranked
documentation matches:

```bash
curl -X POST http://localhost:5000/api/v1/webhook/apexkit-docs \
  -H "Content-Type: application/json" \
  -d '{"query": "how do RLS policies compile to SQL?", "limit": 3}'
```

```json
{
  "query": "how do RLS policies compile to SQL?",
  "limit": 3,
  "mode": "vector",
  "count": 3,
  "results": [
    {
      "id": 12,
      "file_path": "usage/auth-security.md",
      "title": "Authentication & Security",
      "score": 0.8742,
      "distance": 0.5016,
      "content": "..."
    }
  ]
}
```

`limit` defaults to `3` and is clamped to `1..=20`. `score` is cosine similarity
(higher is closer) and `distance` is the raw L2 distance from the vector index.
When no embedder is available on the node, `mode` is `"keyword"`, `distance` is
`null`, and results come from the full-text index instead.

The script is seeded with `visibility: "public"` so it can be shared with tenant and
sandbox scopes, which can then call it without their own copy of the docs:

```javascript
const { results } = await $run.script("apexkit-docs", { query: "webhooks", limit: 5 });
```

## Searching the collection directly

The same data is reachable through the normal record and vector APIs:

```bash
# Filter by path
curl "http://localhost:5000/api/v1/collections/_docs/records?filter={\"file_path\":\"guides/edge-functions.md\"}"

# Semantic search with a text query
curl -X POST http://localhost:5000/api/v1/collections/_docs/search-vector-with-text \
  -H "Content-Type: application/json" \
  -d '{"query_text": "webhook signature verification", "limit": 5}'
```

Avoid `$db.query({ from: "_docs" })`: the SQL query builder treats a leading
underscore as a system table. Use `$db.records.*` (which resolves collections by
name) instead.
