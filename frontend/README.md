# Sauron Frontend

Web UI for Sauron, built with Vite, React 19, TypeScript, Tailwind CSS v4 and shadcn/ui on Base UI. See `CLAUDE.md` for architecture and conventions.

## Development

```bash
pnpm install
pnpm dev
```

The dev server proxies `/api` to `http://localhost:8080`. Production builds go to `dist/` via `pnpm build`; the root `make static` copies them into the backend's `bin/assets`.
