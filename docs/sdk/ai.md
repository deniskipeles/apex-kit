# AI

`apex.ai` drives three things: **AI Actions** (stored prompt templates you can run with
variables), **Architect sessions** (a chat that proposes schema/code changes and can apply
them), and **plugins** (installed capability packs).

| Method | Endpoint | Returns |
| --- | --- | --- |
| `getActions()` | `GET /admin/ai/actions` | `AiAction[]` |
| `createAction(data)` | `POST /admin/ai/actions` | raw response |
| `deleteAction(id)` | `DELETE /admin/ai/actions/{id}` | raw response |
| `run(slug, variables, onChunk?)` | `POST /ai/run/{slug}` | `{ result, metadata }` |
| `getSession()` | `GET /admin/ai/session` | `AiSession` |
| `chat(prompt, model)` | `POST /admin/ai/chat` | `AiSession` |
| `applySessionChanges()` | `POST /admin/ai/apply` | `AiSession` |
| `listPlugins()` | `GET /admin/ai/plugins` | `Plugin[]` |
| `editCode(prompt, currentCode, contextType, model)` | `POST /admin/ai/edit-code` | `{ code }` |
| `exportActions()` | `GET /admin/export-ai-actions` | `Blob` |
| `importActions(file)` | `POST /admin/import-ai-actions` | raw response |

## AI Actions

```ts
const actions = await apex.ai.getActions();

await apex.ai.createAction({
  slug: 'summarise-ticket',
  name: 'Summarise ticket',
  model: 'gpt-4o-mini',
  system_prompt: 'You are a support lead.',
  template: 'Summarise this ticket: {{ ticket }}',
});

await apex.ai.deleteAction(actionId);
```

## Running an action (with token streaming)

`run()` is the only method that streams. It posts `{ variables }` to
`{baseUrl}/api/v1/ai/run/{slug}` with a raw `fetch`, so it bypasses `ApexError` — failures
throw a plain `Error` carrying the response text.

```ts
let output = '';
const { result, metadata } = await apex.ai.run(
  'summarise-ticket',
  { ticket: 'Printer on fire' },
  (chunk) => {
    output += chunk;
    process.stdout.write(chunk);      // token stream, as it arrives
  }
);
```

How the two response shapes are handled:

| Server response | Behaviour |
| --- | --- |
| `text/event-stream` | Reads `data:` lines, skips `[DONE]`, unwraps JSON-encoded strings, turns literal `\\n` into newlines, calls `onChunk` per delta, resolves `{ result: <concatenated text>, metadata: null }` |
| JSON | Returned verbatim (typically `{ result, metadata }`) |

`onChunk` is optional — omit it and you only get the final `result`.

## Architect sessions

The Architect is the agent that proposes changes to a **sandbox**. Run it on a sandbox-scoped
client, not on root:

```ts
const sandbox = apex.sandbox('session-uuid');

const session = await sandbox.ai.getSession();          // current messages, manifest, diff
await sandbox.ai.chat('add a likes counter to posts', 'claude-sonnet-4');
await sandbox.ai.applySessionChanges();                 // write the proposed changes
```

| Field on `AiSession` | Meaning |
| --- | --- |
| `messages` | `{ role: 'user' \| 'assistant', content }[]` |
| `current_manifest` | The proposed project manifest |
| `diff_summary` | Human-readable summary of what would change |
| `last_error` | Populated when the last apply failed |

Applying is not automatic: `chat()` only updates the session, `applySessionChanges()` commits it.
After a successful apply, publish or promote the sandbox through
`apex.admins.publishSandbox(id)` — see [admin-system.md](admin-system.md#sandboxes).

## Plugins

```ts
const plugins = await apex.ai.listPlugins();
plugins[0];   // { id, name, version, description?, manifest, created_at }
```

## Code editing

```ts
const { code } = await apex.ai.editCode(
  'add rate limiting to this handler',
  currentSource,
  'script',              // context_type: what kind of file you are editing
  'gpt-4o'
);
```

`editCode` is a single-shot rewrite: it returns the full new source, so diff or replace
client-side. It does not touch the database.

## Export and import

```ts
const blob = await apex.ai.exportActions();
await apex.ai.importActions(fileFromInput);
```

`exportActions()` returns a `Blob` from a raw `fetch` and does not throw on HTTP errors — check
`blob.size` if you need to detect an empty export.

## Types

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

interface AiSession {
  id: string;
  name: string;
  messages: Array<{ role: 'user' | 'assistant'; content: string }>;
  current_manifest?: any;
  diff_summary?: string;
  last_error?: string;
  created_at: string;
}

interface Plugin {
  id: string;
  name: string;
  version: string;
  description?: string;
  manifest: any;
  created_at: string;
}
```
