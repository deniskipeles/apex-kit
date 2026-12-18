# ApexKit Admin Dashboard

The React front end that ships inside the ApexKit binary. It is a single-page app served
from `/_dashboard` by the Rust server, and it talks to the same origin through `/api`.

**Stack:** React 19, Vite, TypeScript, Tailwind CSS, Zustand, Monaco Editor.

## Local development

```bash
npm install
npm run dev
```

The dev server proxies `/api` and `/uploads` to the backend. Point `VITE_API_URL` at a
running instance (default `http://127.0.0.1:5000`) in `.env.local`:

```env
VITE_API_URL=http://127.0.0.1:5000
GEMINI_API_KEY=your_key   # optional; baked into the client build for AI features
```

## Checks

Nothing in CI lints or type-checks this package, so these are your gate:

```bash
npm run lint          # eslint, --max-warnings 0
npx tsc --noEmit      # types
npm run format:check  # prettier
npm run build         # vite build -> dist/
```

## Shipping the dashboard inside the binary

The Rust server embeds `static/` with `rust-embed` and serves the dashboard from
`static/dashboard`, so a production build has to be copied there:

```bash
npm run build
mkdir -p ../static/dashboard
cp -r dist/* ../static/dashboard/
```

The release workflow (`.github/workflows/build.yml`) performs the same copy. Note that the
`openhands-dev.yml` pipeline does **not** rebuild the UI: it compiles and tests Rust against
whatever `static/dashboard` is committed.
