# Command-line reference

One binary is both the server and the admin tool. Run it with no subcommand and it boots the
API; run it with a subcommand and it performs the task and exits without opening a port
(`crates/apexkit-cli/src/main.rs`).

```bash
apexkit                     # start the API on port 5000
apexkit --port 8080         # PORT env var works too
apexkit --version
```

| Flag | Env | Default | Meaning |
| :--- | :--- | :--- | :--- |
| `-p`, `--port` | `PORT` | `5000` | Port the HTTP listener binds to. |

A `.env` file in the working directory is loaded with override semantics: values there win over
the container environment.

## Subcommands

| Command | What it does |
| :--- | :--- |
| [`user`](#user) | create users and admins, reset passwords, list accounts |
| [`data`](#data) | re-index, export a collection, prune logs |
| [`wasm`](#wasm) | fetch, import and cache WASM binaries for scripts |
| [`backup`](#backup) | archive the root and tenant storage, fully or selectively |
| [`restore`](#restore) | restore an archive produced by `backup` |

### user

```bash
apexkit user create --email admin@example.com --password 'secret' --role admin
apexkit user reset-password user@example.com
apexkit user list
```

| Option | Meaning |
| :--- | :--- |
| `--email` | required; validated for an `@` |
| `--password` | prompted for when omitted |
| `--role` | `admin` or `user`, defaults to `user` |

### data

```bash
apexkit data reindex 12            # rebuild the Tantivy index for collection 12
apexkit data export 12 --pretty    # JSON to stdout
apexkit data prune-logs            # drop every log row
```

Collection ids are integers; read them from `GET /api/v1/collections` or the dashboard URL.
`reindex` is the fix for a collection whose full-text results look stale after a bulk import.

### wasm

```bash
apexkit wasm --get https://example.com/ffmpeg.wasm --name ffmpeg
apexkit wasm --file ./processor.wasm --name processor
apexkit wasm --list
```

Downloads or imports the module, sanitises it, precompiles it and caches it under
`.cache/wasm`, which is where the scripting runtime looks when a script imports a WASM
module. `--name` creates the readable symlink the import uses.

### backup

```bash
apexkit backup --root --tenants="client-a,client-b"
apexkit backup --root="*" --tenants="client-a(*),client-b(*)" --out /backups
```

| Option | Meaning |
| :--- | :--- |
| `--root[=FILES]` | include the root environment; `FILES` is a comma-separated list or `*` |
| `--tenants` | comma-separated tenant ids, each optionally with `(files)` or `(*)` |
| `-o`, `--out` | directory for the archive |

With no file list the backup takes the **default** set: core database, data database, system
database, `public/` and `uploads/`. `(*)` adds the optional stores — vectors, logs and the
compiled search indexes. Named lists pick exactly those stores:

```bash
apexkit backup --root --tenants="client-a(indexes),client-b(vectors.db,logs.db)"
```

The full option set and the on-disk layout are in
[Backup & restoration](../guides/backup-cli.md).

### restore

```bash
apexkit restore ./apexkit-backup-20260101_120000.tar.gz
apexkit restore ./apexkit-backup-20260101_120000.tar.gz --yes
```

`restore` extracts to `storage/tmp/cli_restore_<timestamp>` first, then copies each store back
into place, asking for confirmation unless `--yes` is passed. Stop the server before restoring:
nothing coordinates the copy with a running process.

## Exit codes

`0` on success, `1` with `❌ CLI Error: …` on stderr for any failure, including a missing
archive, a failed extraction or a rejected email. Subcommands never start the HTTP server, so
they are safe to run next to a live instance — except `restore`, which writes to the same
storage.
