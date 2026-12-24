# Files & Storage

`apex.files` covers the storage bucket: listing, uploading (single-shot or chunked/resumable),
deleting, building public or signed URLs, generating OpenGraph images, and reconciling files
that exist in storage but not in the database (or the other way round).

Uploads are stored per scope, so `apex.tenant('acme').files.upload(file)` lands in that
tenant's storage, and `apex.sandbox(uuid)` in the sandbox's copy.

| Method | Endpoint | Returns |
| --- | --- | --- |
| `list(page = 1, perPage = 20)` | `GET /storage/files` | `ListResult<StoredFile>` |
| `upload(file)` | `POST /storage/upload` | `StoredFile` |
| `uploadResumable(file, options?)` | `POST`/`PATCH /storage/upload/tus` | `ResumableUploadControl` |
| `delete(id)` | `DELETE /storage/files/{id}` | raw response |
| `listOrphans()` | `GET /admin/storage/orphans` | `{ storage_orphans, db_orphans }` |
| `resolveOrphans(action)` | `POST /admin/storage/orphans` | `{ success, processed }` |
| `getFileUrl(filename, options?)` | `GET /storage/file/{name}` (direct) | `string`, or `Promise<string>` when signed |
| `getOpenGraphUrl(template, data, options?)` | `GET /storage/files/opengraph` (direct) | `string` |

## List and delete

```ts
const files = await apex.files.list(1, 50);
files.items[0];   // { id, filename, original_name, mime_type, size, url, created_at }

await apex.files.delete(fileId);
```

`delete` takes the file **id**, not the filename.

## Simple upload

```ts
const input = document.querySelector<HTMLInputElement>('#file')!;
const stored = await apex.files.upload(input.files![0]);

stored.id;             // storage id
stored.filename;       // name to pass to getFileUrl()
stored.size;
```

`upload` posts a `multipart/form-data` body containing a single `file` field and resolves with
the stored file record. It is one request — fine up to the server's request size limit.

## Resumable upload

For large files, or when the connection may drop, use the TUS-backed chunked upload:

```ts
const control = apex.files.uploadResumable(file, {
  chunkSize: 1024 * 1024,                            // default 512 KB
  metadata: { owner: '42' },                          // extra TUS metadata
  onProgress: ({ bytesUploaded, bytesTotal, percentage }) => console.log(percentage),
  onSuccess: (res) => console.log('done', res.id, res.url),
  onError: (err) => console.error(err),
});

await control.promise;      // resolves { id, url, filename }
// control.pause(); control.resume(); control.abort();
```

How it behaves:

1. `POST {baseUrl}/api/v1/storage/upload/tus` with `Tus-Resumable: 1.0.0`, `Upload-Length` and
   `Upload-Metadata` (`filename`, `filetype`, plus your `metadata`, base64-encoded). The server
   answers with a `Location` header; relative locations are resolved against `baseUrl`.
2. One `PATCH` per chunk with `Upload-Offset`, continuing until `offset >= file.size`. Each
   response's `Upload-Offset` header drives the next chunk, and `onProgress` fires per chunk.
3. The final response's `X-File-Id` / `X-File-Url` headers become `{ id, url }`.

| `ResumableUploadOptions` | Type | Default |
| --- | --- | --- |
| `chunkSize` | `number` (bytes) | `524288` (512 KB) |
| `metadata` | `Record<string, string>` | — |
| `onProgress` | `({ bytesUploaded, bytesTotal, percentage }) => void` | — |
| `onSuccess` | `({ id, url, filename }) => void` | — |
| `onError` | `(error: Error) => void` | — |

`ResumableUploadControl`: `pause()`, `resume(): Promise<void>`, `abort(): Promise<void>`,
`promise: Promise<{ id, url, filename }>`.

Two sharp edges in the current implementation:

- `pause()` sets a flag that stops further chunks, but the `promise` you already hold never
  settles. Await `control.resume()` (which continues from the last acknowledged offset) instead
  of awaiting the original promise if you may pause.
- `abort()` marks the upload aborted and sends a TUS `DELETE` for the upload location; the
  in-flight `promise` rejects.

If you use an API key rather than a JWT, `setHeader('x-api-key', ...)` on the client is
forwarded to the TUS requests too.

## Building URLs

`getFileUrl` has three modes:

```ts
// 1. Absolute URL in, same URL out
apex.files.getFileUrl('https://cdn.example.com/a.png');

// 2. Public URL (synchronous) with image transformations
apex.files.getFileUrl('a.png');                                  // {base}/api/v1/storage/file/a.png
apex.files.getFileUrl('a.png', 'small');                         // shorthand: ?thumb=small
apex.files.getFileUrl('a.png', { thumb: 'small', format: 'webp', quality: 80, blur: 5 });

// 3. Signed URL (asynchronous) — needs read permission on the file
const signed = await apex.files.getFileUrl('private/report.pdf', { signed: true, expiresIn: 3600 });
```

| Option | Type | Notes |
| --- | --- | --- |
| `thumb` | `string` | Named thumbnail preset, e.g. `small` |
| `format` | `string` | `webp`, `jpeg`, `png` |
| `quality` | `number` | 1–100 for lossy formats |
| `blur` | `number` | Blur radius |
| `signed` | `boolean` | Switches to the async signed flow |
| `expiresIn` | `number` | Seconds, signed flow only |

The signed flow calls `GET /storage/files/{filename}?expires_in=...`, which answers
`{ signed_url }`; transformation parameters are appended to the returned URL. Because the
return type is `string | Promise<string>`, use `await` unconditionally — awaiting a plain
string is a no-op.

## OpenGraph images

Render a social preview from a template plus text/image placements:

```ts
const ogUrl = apex.files.getOpenGraphUrl(
  'blog-card',
  [
    { type: 'text', value: 'Shipping v0.1.0', target: 'title' },
    { type: 'image', value: avatarUrl, target: 'avatar' },
  ],
  { format: 'png', quality: 90 }
);

// <meta property="og:image" content={ogUrl} />
```

- `template` is the template slug or the base64 of an inline template.
- `data` maps up to **8** objects; more throws `Error('Maximum of 8 OpenGraph data objects allowed.')`.
- The URL is fully encoded and points at `{baseUrl}/api/v1/storage/files/opengraph`.
- Nothing is fetched — this is a pure URL builder, safe to call during render.

## Orphans

Storage files and database rows can drift after failed writes. `listOrphans` reports both
directions, `resolveOrphans` applies one fix:

```ts
const { storage_orphans, db_orphans } = await apex.files.listOrphans();
// storage_orphans: [{ filename, size }]  files on disk with no DB row
// db_orphans:      [{ id, filename }]    DB rows with no file on disk

await apex.files.resolveOrphans('register_storage');   // adopt disk files into the DB
await apex.files.resolveOrphans('flush_storage');      // delete disk files with no DB row
await apex.files.resolveOrphans('flush_db');           // delete DB rows with no file
```

Both are admin operations and resolve `{ success, processed }`.

## Types

```ts
interface StoredFile {
  id: string;
  filename: string;
  original_name: string;
  mime_type: string;
  size: number;
  url: string;
  created_at: string;
}
```

See [types.md](types.md) for `ResumableUploadOptions` and `ResumableUploadControl`.
