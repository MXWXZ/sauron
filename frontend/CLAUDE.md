# CLAUDE.md

Guidance for Claude Code in `frontend/` — Sauron's web UI (Vite + React 19 + TypeScript, Tailwind CSS v4, shadcn/ui on Base UI, Lingui v6, TanStack React Query v5, pnpm).

## Project conventions

- This session owns `frontend/` only: never modify, create or delete files outside it. The repo root and backend (`sauron/`, `migration/`) belong to a separate session. The root `CLAUDE.md` also loads here; its rules apply, including: ask instead of assuming, get explicit approval before adding any dependency, edit files only with the editor tools (never shell scripts), and use Conventional Commits.
- Tilt (root `Tiltfile`) runs Postgres, the backend and this dev server. Never start or restart services yourself; after changes, validate with the pnpm commands below.
- All user-facing copy is localized (en-US / zh-CN); never hard-code UI strings.
- Write code comments in English and only where they explain non-obvious intent or constraints.

## Commands

Run from `frontend/` with pnpm:

- `pnpm install` — install dependencies
- `pnpm dev` — Vite dev server (Tilt manages it)
- `pnpm build` — `tsc -b && vite build` → `dist/`
- `pnpm lint` — ESLint
- `pnpm exec tsc -b` — the real type check (`pnpm typecheck` runs `tsc --noEmit` against the solution-style root tsconfig, which resolves no files)
- `pnpm format` — Prettier (TS/TSX)
- `pnpm preview` — serve the production build
- `pnpm extract` — update the Lingui catalogs (`pnpm exec lingui extract --clean` also drops obsolete entries)

No test runner is configured.

## Repo integration

- API calls use relative `/api/...` paths. In dev, Vite proxies `/api` → `http://localhost:8080`; in production the backend serves this build from `bin/assets` on the same origin.
- Root `make static` runs `pnpm install && pnpm build` and copies `dist/` into `bin/assets`.
- The root `Tiltfile` runs `pnpm dev` here and watches `package.json`, `pnpm-lock.yaml` and `vite.config.ts`; source edits are handled by Vite HMR.

## Architecture

- **Entry & routing**: `src/main.tsx` wires `QueryClientProvider` (queries use `retry: false` because `apiRequest` already toasts failures), `I18nProvider`, `ThemeProvider` and `BrowserRouter`. Routes are declared in `src/App.tsx` from `src/lib/routes.ts`, the single source of route paths shared with `nav.ts`: login at `/`, authed pages under `AppLayout` (`/dashboard`, `/request-logs`, `/virtual-keys`, `/upstream-llms`, `/router-policies`, `/setting`), and a 404 rendered in-shell when authenticated, fullscreen otherwise.
- **API layer**: all requests go through `apiRequest` (`src/lib/api.ts`). It uses the `{ code, message, data }` envelope (business errors are HTTP 200 with `code != 0`), attaches the bearer token from `localStorage`, sends the active locale as `lang`, toasts every failure unless `silent: true`, and on 401 clears the session and hard-navigates to login. Array query parameters keep literal `[]` (`enable[]`, `endpoint[]`); the query string is built by hand because `URLSearchParams` would percent-encode the brackets.
- **Pages**: `src/pages/<resource>/` holds the page, its local `api.ts` (types, query keys, fetchers) and its dialogs. The three CRUD lists (`virtual-keys`, `upstream-llm`, `router-policy`) deliberately mirror each other: page/size state, debounced search, sortable columns, page-scoped selection with batch delete, `keepPreviousData`, query-root invalidation on create/delete, and PATCH responses written back into the list/detail caches. New list pages should follow the same shape. Upstream LLMs also edit per-model endpoint overrides (`model_endpoints`) from the arrow on each model badge; a model without an override uses the upstream's default endpoints, and removing a model from the schema drops its override. The create/clone dialog can switch to batch add, sending the shared template plus one name/API-key item per upstream to `/upstream-llms/batch-create`; selecting multiple rows exposes batch edit, which applies the first selected upstream's changed fields to all ids via `/upstream-llms/batch-update` (name/API key excluded). Virtual keys also manage per-key MCP tool grants through `/virtual-keys/{id}/mcp-tools` (searchable/paginated upstream-MCP table with tool badges, status/enabled columns, per-tool and per-row/batch removal, plus an add picker over enabled upstreams that expands into tools); upstream MCPs only cache the tools fetched from the server and do not toggle them. `dashboard` shows `GET /statistics/requests/summary` as metric cards with time-range tabs (`1h/12h/24h/7d/30d`) plus a custom-range picker (shared `TimeRangeFilter`); statistics requests send explicit `from`/`to`, and series requests add a `grain` (`m`/`h`/`d`, auto-enlarged by the backend) whose effective value comes back in the response; an interactive area chart from `/statistics/requests/series` (metric switch for requests/tokens/cost), plus ranked upstream/virtual-key lists from `/statistics/requests/upstreams|virtual-keys` (server-side `q` filter and `sort` by requests, cost or total tokens, with five rows per page and compact pagination; clicking a row opens a dialog with a complete summary (requests, success rate, total/input/cached/output tokens, cost, queue/TTFT/total latency) and the same metric-switch trend chart with its own range tabs and custom-range picker); a toolbar pill switch swaps the content below among the scheduler dashboard (the default: live `/statistics/scheduler/summary` cards for in-flight/queued/load/upstreams, a tabbed average/peak trend for in-flight, queued and load from `/statistics/scheduler/series`, and a live searchable/sortable upstream table from `/statistics/scheduler/upstreams` whose rows open per-upstream trend dialogs with the same tabbed chart; the cards and table are live snapshots while the chart follows the toolbar range), this LLM dashboard, and the MCP dashboard (`/statistics/mcps/*`: summary cards, metric-switch trend, and ranked upstream/virtual-key/tool lists; all three lists open trend dialogs, with tool series filtered by the upstream MCP id and tool name), with a short fade-out/fade-in-rise transition that is skipped under `prefers-reduced-motion`; `request-logs` is a read-only list with a filter bar and a detail dialog; `settings` is a grouped form with per-row mutations.
- **Shared building blocks**: generic components live in `src/components/` (dialogs, `AutoRefreshControls` for pages with polling, `FormRow`, `MultiSelectFilter`, `TimeRangeFilter`, `ExpandableChecklist`, `PaginationControl`, quota/pricing inputs, `StatusCell`, `SortableHead`, …), model-schema UI in `src/components/model-schema/`, and shadcn primitives in `src/components/ui/`. Page-local components stay with their page. Shared helpers live in `src/lib/` (`api`, `format`, `money`/`quota`/`schedule` for billing, `i18n`, `routes`, `use-*` hooks).
- **shadcn/ui**: primitives come from Base UI (`@base-ui/react`), not Radix — adapt examples accordingly. Add components with `npx shadcn@latest add <name>` or via the shadcn skill. `SelectContent` always opens downward; `Select.Value` shows the raw value unless an `items` map or `itemToStringLabel` is passed, so pass one when labels differ from values. Charts use the shadcn `chart` wrapper around Recharts (`recharts` is a project dependency).
- **Styling**: Tailwind CSS v4 is CSS-first — there is no `tailwind.config.js`; design tokens are CSS variables in `src/index.css`. Merge classes with `cn`, build variants with `cva`.
- **i18n**: Lingui v6 with locales `en-US` / `zh-CN`; catalogs are `src/locales/{locale}/messages.po`. Use `msg` / `<Trans>` / `t`; after adding messages run `pnpm extract` and fill translations by hand. Numbers and dates use native `Intl` with the active locale.
- **TypeScript & lint**: strict, with `verbatimModuleSyntax`, `erasableSyntaxOnly`, `noUnusedLocals` and `noUnusedParameters`; imports use the `@/*` alias and keep file extensions. Prettier: no semicolons, double quotes, 2-space indent, 80 columns, with Tailwind classes sorted by the plugin.
