# Production Deployment Guide

Moving from local development to a production environment requires careful consideration of security, persistence, and performance.

## 1. Environment Variables

Configure your ApexKit instance using environment variables.

| Variable | Description |
| :--- | :--- |
| `PORT` (or `--port`) | The port the server listens on. Default `5000`. |
| `APEXKIT_MASTER_KEY` | 32-byte base64 master key for the vault. Also used as the bearer token for node-to-node replication. Generated and printed on first boot when unset, so set it explicitly in production. |
| `APEXKIT_MASTER_URL` | Upstream node URL for a replica. |
| `APEXKIT_FORCE_HTTP_REPLICATION` | Set to `true` to use HTTP instead of the WebSocket replication stream. |
| `APEXKIT_MOUNTED_FILE_STORAGE` | Base directory for uploaded files when storage is on a mounted volume; keys are resolved under it instead of the working directory. |
| `APEXKIT_ROOT_DOMAIN` | Root domain used for tenant subdomain routing; injected into the dashboard at boot. |
| `APEXKIT_API_KEY` | Root admin key accepted by the VS Code live-sync endpoint (`/dev/sync`). |
| `APEXKIT_TMP_DIR`, `APEXKIT_WASM_CACHE_DIR` | Override the temp and WASM cache directories. |
| `APEXKIT_VECTOR_*`, `APEXKIT_VISION_*`, `HF_TOKEN` | Embedding model selection and Hugging Face access. |
| `STRIPE_SECRET`, etc. | Any custom variables for your Edge Functions; scripts read them through `$env`. |

SQLite databases and the file tree live under `storage/` relative to the working directory, so
in a container that means `/app/storage`. There is no storage-path environment variable: mount
the volume there (or point `APEXKIT_MOUNTED_FILE_STORAGE` at it for uploads only).

Runtime limits are tunable too, and all of them are optional: `FILE_UPLOAD_LIMIT`,
`ARCHIVE_LIMIT`, `CACHE_TTL`, `SCRIPT_CACHE_SIZE`, `SCRIPT_EXECUTION_TIMEOUT`,
`DB_BATCH_SIZE`, `DB_FLUSH_MS`, `QUEUE_*` (job timeouts and CPU windows) and
`SCOPE_HTTP_LIMIT` / `SCOPE_EXECUTION_LIMIT` (per-tenant quotas).

## 2. Persistence

Mount a persistent volume at `/app/storage`, where the container writes every database and
uploaded file. If you are using Docker:

```bash
docker run -p 5000:5000 \
  -v /mnt/data/apexkit:/app/storage \
  deniskipeles/apexkit:latest
```

## 3. Reverse Proxy (Nginx / Caddy)

We recommend running ApexKit behind a reverse proxy for SSL termination and request logging.

### Example Caddyfile:
```caddy
api.yourdomain.com {
    reverse_proxy localhost:5000
}
```

## 4. Database Backups

ApexKit includes an automated backup system.

- **Manual Backup**: **Admin > Backups > Create Backup**, or `POST /api/v1/admin/backup`.
- **Listing and download**: `GET /api/v1/admin/backups` and
  `GET /api/v1/admin/backups/{filename}`.
- **Restore**: `POST /api/v1/admin/restore` from a server-side archive, or
  `POST /api/v1/admin/backups/{filename}` to restore an uploaded one.
- **Scheduled**: configure the schedule and S3 target in **Settings > System Backups**; the
  built-in cron scheduler runs it, so no external timer is needed. Backup retention is capped
  by `MAX_BACKUPS` in the S3-syncing hosting scripts (see `hosting/README.md`).
- **CLI**: `apexkit backup --out <file>` and `apexkit restore <file>` work offline, which is
  what the stateless hosting entrypoints use.

## 5. Security Checklist

- [ ] **Change the Admin Password**: Ensure you are not using the default `password`.
- [ ] **Enable HTTPS**: Never run an API in production over plain HTTP.
- [ ] **Configure CORS**: Limit which domains can access your API.
- [ ] **Set Security Policies**: Ensure collections are not `public` unless intended.
- [ ] **Use API Keys**: Use scoped keys for internal services instead of the master admin account.

## 6. Scaling with Replicas

For high-traffic applications, use **Replicas** to scale read operations.

1. Deploy a Master node.
2. Deploy multiple Replica nodes pointing to the Master.
3. Use a Load Balancer (like Cloudflare or AWS ALB) to distribute traffic.

## 7. Monitoring

ApexKit exposes system logs via the dashboard and an internal API.
- **Logs**: Monitor `/api/v1/admin/logs`.
- **Metrics**: ApexKit is compatible with standard Prometheus exporters via specialized plugins.
