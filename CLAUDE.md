# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Conventions

- ⚠️ **IMPORTANT — no assumptions**: never make assumptions, pick defaults, or invent hypothetical scenarios for the user; whenever a question arises, ask the user and wait for their explicit answer.
- ⚠️ **IMPORTANT — session boundaries**: `frontend/` and the repo root are worked on in **separate sessions**. This session must **NEVER** modify, create, or delete any file under `frontend/` — no exceptions. Not for API changes, not for type fixes, not "just a small tweak". The frontend session handles that side exclusively; stop at the backend boundary and leave the frontend binding to the other session.
- Write code comments in English.
- Running and hot-reloading of services is managed by a separate Tilt instance the user controls (see root `Tiltfile`) — this applies to **all** services, present and future. After modifying service code (or the Tiltfile itself), only validate syntax/compilation; never run `tilt up`/`tilt down`/`tilt ci` and never manually start/restart/reload any service — Tilt's watch loop handles builds, restarts, and reloads. The Tiltfile starts Postgres via `docker_compose` and the backend as a `local_resource` that calls `make build` / `make run`, so those Makefile targets must keep working.
- Prefer mature, well-established libraries over reimplementing functionality yourself. However, introducing any new package/dependency requires the user's explicit approval first.
- Never write files outside the project directory and `/tmp`. Any temporary or test files created inside the project directory must be deleted after use.
- Never modify files via shell tools (`python`, `sed`, `awk`, `perl`, shell redirections, ...). All file creation and edits must go through the Write/Edit tools — scripted rewrites have repeatedly corrupted files (wrong insertion points, mangled blocks) and bypass read-before-edit safety checks.
- Git commits follow the Conventional Commits spec: `<type>(<scope>): <subject>` (e.g. `feat(kanzaki): ...`, `fix(aiwass): ...`, `chore: ...`), subject in English, imperative mood, no trailing period.
- Keep `CHANGELOG.md` up to date: add every feature under `## New`, every behavior change under `## Changed`, and every fix under `## Fixed` in the current version, one concise line each; never edit released sections.

## Overview

Sauron is an LLM gateway (API proxy) written in Rust. It exposes an admin API for virtual keys, upstream LLMs and CEL router policies, plus OpenAI/Anthropic-compatible gateway endpoints with routing, retry, request logging, quota control and protocol conversion. The React frontend lives in `frontend/` and is served statically from `bin/assets` in production.

Workspace (edition 2024):

- `sauron/` — the main service binary (actix-web 4 via `actix-cloud`)
- `migration/` — SeaORM migrations for PostgreSQL
- `nazgul/` — lossless-as-possible conversion between OpenAI Chat Completions, OpenAI Responses and Anthropic Messages wire protocols, reporting every unavoidable loss

## Commands

Run from the repository root; the `Makefile` wraps most workflows (`make help`):

- Build: `make build` (debug) / `make build_release` (locked release)
- Run: `make run` (builds, copies the binary and configs into `bin/`, then `./sauron run -v`), or `cargo run -p sauron -- run` (`-d` restarts on shutdown)
- Bootstrap the admin user before the first run: `cargo run -p sauron -- admin init <username> <password>` (`-f` overwrites)
- Validate a config file: `cargo run -p sauron -- check [-c conf.yml]`
- Test: `cargo test -p sauron`; lint: `make check` (clippy `-D clippy::all` + `cargo fmt --check`)
- Start Postgres: `docker compose up -d postgres` (reads `.env`); Redis is optional and configured via `cache.type`/`cache.dsn`
- Do **not** run `make static` (it writes under `frontend/`)

`migration` is library-only; pending migrations are applied by `db::init` on service start and by `admin init`.

## Architecture

### Startup and CLI

`src/cmd/mod.rs::init` loads and validates the config, builds the i18n locale, connects PostgreSQL and runs migrations, selects the cache backend (`memory` or `redis`) and builds `GlobalState`. `src/cmd/run.rs` additionally requires an initialized admin user (`SettingService::init_setting` creates missing runtime settings from `setting::DEFAULTS`), then starts actix-web: admin API under `/api`, gateway routes at the root, SPA from `./assets` with `index.html` fallback, security headers, trace-id/real-ip/language middleware, request logging and compression. `src/cmd/admin.rs` implements `admin init` (Argon2 password hash stored in `settings`).

`src/main.rs` defines the clap CLI (`run` / `check` / `admin init`) with global `-c/-v/-q/--log-json`. `SauronResponse` is generated from `sauron/response/sauron.yml` into `OUT_DIR/response.rs` by `build.rs`.

### HTTP/API layer

CRUD resources live in `src/core/<resource>/` (`auth`, `router_policy`, `setting`, `virtual_key`, `upstream_llm`, `upstream_mcp`, `mcp_log`) with the same split: `mod.rs` (DTOs), `api.rs` (handlers), `service.rs` (business logic + error enum), `repo.rs` (SeaORM; `#[default_repo(entity)]` generates `find`/`find_by_id`/`delete_all`/`delete`/`count`). `gateway/`, `request_log/` and `route_cache/` are supporting modules.

Routes are registered in `src/core/mod.rs`: `new_api()` for `/api` (admin/guest checkers) and `new_gateway_api()` for provider endpoints (`new_user_checker()`; LLM endpoints are mounted both as `/<provider>/<endpoint>` and `/<provider>/v1/<endpoint>`, with authenticated `/openai`/`/anthropic` 404 fallbacks). `/mcp/{name}` is the virtual-key-authenticated MCP proxy. Register literal paths such as `/virtual-keys/batch-delete` before `/{id}` routes. Upstream LLMs also expose `POST /upstream-llms/batch-create` (one shared `template` plus `items[{name, api_key}]`) and `PATCH /upstream-llms/batch-update` (`ids` plus one shared `patch` without `name`/`api_key`); both run in a single transaction, batch create returns the created `id`/`name` pairs and batch update returns the updated count.

Response helpers (`finish!`, `finish_ok!`, `finish_created!`, `finish_data!`, `finish_err!`) live in `src/api.rs`. Error codes in `sauron/response/sauron.yml` need matching message keys in `sauron/locales/en-US.yml` and `zh-CN.yml`. `error_middleware` logs every request and drops 5xx bodies unless the response carries `KeepErrorBody`. Time-range query parameters are `from` (inclusive) and `to` (exclusive) across list and statistics endpoints.

List endpoints use `PaginationParam`, `Condition::new_all().add_option(...).parse_sort_option(...).add_page(...)` and `PageData`; only whitelisted sort columns are honored. `q` search is case-insensitive: whitespace separates OR groups, `+` joins terms with AND, and `%`/`_`/`\` are escaped (`ilike_query`/`ilike_term`/`json_key_term_expr` in `src/core/mod.rs`).

Router-policy CEL expressions bind `model` and `headers`, plus `random([[target, weight], ...])` and `optimize([target, ...])` (`src/core/cel.rs`). `optimize` reorders targets by the scheduler's `queued + in_flight` load per upstream, ascending and random among ties; idle and unlimited upstreams count as zero (unlimited ones are excluded from the load even while they report in-flight traffic), and it is only evaluated when the session route cache misses.

### LLM gateway

`new_gateway_api()` mounts `/openai/models`, `/anthropic/models`, `/anthropic/messages`, `/anthropic/messages/count_tokens`, `/openai/chat/completions` and `/openai/responses`. The request-log middleware (`gateway::log_request`) runs inside the auth checker, creates the `request_logs` row, inserts `RequestLogContext` and captures bodies into `request_log_bodies` for POST requests when `request.log_data` is on.

Each upstream declares its default supported `endpoints` (`openai.chat_completions`, `openai.responses`, `anthropic.messages`, `anthropic.count_tokens`), overridable per model id by `model_endpoints`, and one `api_key`, `model_schema`, `pricing` and `quota`; `openai_base` is required for OpenAI endpoints, `anthropic_base` for the Anthropic endpoints. `core/conversion.rs` maps the requested endpoint to the upstream endpoint: native endpoints are never converted; otherwise nazgul converts, preferring Responses over Chat for Anthropic requests, Chat over Anthropic for Responses requests, and Responses over Anthropic for Chat requests. `anthropic.count_tokens` is native-only (no other protocol has an equivalent) and its response `input_tokens` is not recorded as usage. Each policy's `conversion` mode (`never`/`native_first`/`always`) gates and orders candidates: `native_first` moves native candidates ahead of converted ones only while at least one native candidate still has a free slot; when a policy that orders its targets with `optimize` finds every native candidate at its concurrency limit (`in_flight >= max_concurrency`, unlimited upstreams excluded), the load order is kept so an idle converted upstream can be chosen.

`gateway/api.rs::gateway_messages` parses `model`/`stream` and calls `resolve_route`:

- The session route cache is keyed by gateway endpoint, virtual key and SHA-256 of the session id (`x-sauron-session` first, then Claude Code agent/session, OpenCode/generic session headers, or the Codex metadata header). A cached route is reused only while its policy is still authorized, enabled and unmodified (policy fingerprint), and its upstream still supports the cached endpoint for the cached model under the policy mode.
- Otherwise enabled policies authorized to the key are evaluated in ascending priority. `condition` must return `true`; `policy` returns `"reject"`, `"continue"`, one target or a list of targets. Targets are `<upstream>.<model>` (replace the model) or `<upstream>` (pass the client model through); invalid or unusable targets are skipped. Endpoint support is resolved from the target model's `model_endpoints` override, falling back to the upstream default. The first policy with usable targets supplies the candidates.

Candidates are forwarded in order, retrying on failure (non-2xx, transport error, output conversion error). `gateway/upstream.rs` builds a per-request reqwest client from `idle_timeout` (read timeout between chunks) and `timeout` (total), converts the body with nazgul when non-native, rewrites the model, forwards only protocol headers (`anthropic-version`, `anthropic-beta`; a default Anthropic version is added for converted requests) and converts buffered/error/SSE responses back to the client protocol. Per-chunk usage is parsed from the raw upstream protocol. OpenAI Chat streaming requests get `stream_options.include_usage` forced; the extra usage chunk is hidden only for native Chat streams. Input conversion failures return 400 without counting against the upstream breaker.

Request logs store `request_endpoint` (client), `upstream_endpoint` (forwarded), `losses`, lifecycle timings and per-attempt `cost`; retries are chained through `parent_id`, and the successful route is cached in the session. The list API filters by independent `request_endpoint[]`/`upstream_endpoint[]` parameters, `converted` (client and upstream endpoints differ) and `losses` (conversion losses recorded) booleans, and omits detail-only fields (`session_id`, `user_agent`, `request_params`, `losses`, `stop_reason`). Request-log list/detail include `output_tps`, and LLM statistics aggregate it as summed output tokens over summed output duration (streaming: `output_ms`; non-streaming: `ttft_ms + output_ms`) across completed requests.

Failures update `last_error` and a cache-only breaker. Any actual upstream failure increments `failure_count`; above `max_retry`, `cooldown_until` backs off exponentially from 10s up to `max_cooldown`. Client disconnects still count as successful attempts: they cache the session route, reset the breaker and clear `last_error`, but the request log records no error. Cooling upstreams are skipped like disabled ones; any success resets the breaker. Breaker state lives in MemoryDB, not PostgreSQL.

Cost control (`core/billing/`, `core/upstream_limit.rs`) adds per-model prices (per 1M tokens, UTC price periods), upstream and virtual-key daily/monthly quotas (decimal strings in the global `billing.currency`, default `CNY`), usage accumulation in `usage_counters`, and a cache-only quota cooldown until the next reset. Enforcement is best-effort: usage is recorded asynchronously after the response, so concurrent requests can overshoot. A virtual key over quota is rejected (429) or allowed through with its `degraded_priority`, which is the scheduler priority. Admin reset endpoints zero the current counters without touching breaker state or historical logs.

The scheduler (`gateway/scheduler.rs`) enforces `max_concurrency` per upstream: attempts queue in `(priority, FIFO)` order, `N-1` slots are reserved for priority order, and the last slot is shared FIFO with lower-priority waiters taking precedence over same-priority leftovers. Unlimited upstreams (`max_concurrency = 0`) never queue but record a TTL occupancy key so their in-flight count is reported. State lives in MemoryDB (`scheduler:<upstream id>:*`), slots are leased until the upstream output ends or `timeout + 3s`, and a storage failure returns 503 (unlimited occupancy tracking is best-effort and never rejects). `/statistics/scheduler/{summary,upstreams,series}` report it: `summary` splits `total_in_flight` (all upstreams) from `limited_in_flight` (slot-limited upstreams, also the numerator of `load`), the first two endpoints scan the live MemoryDB state, while `series` aggregates `scheduler_samples`, written once per upstream per minute by a background sampler (`ON CONFLICT DO NOTHING`, so multiple instances are safe).

`route_cache/` caches authorized policy ids, policy rows, upstream rows (including negative entries), MCP upstream rows by name, and per-key MCP tool grants under per-namespace generation counters, so a stale cache fill cannot overwrite an invalidation. Upstream MCP and grant mutations invalidate the affected names/sets; forwarding `last_error` changes refresh the cached upstream row in place.

### Metrics

`GET /metrics` at the application root serves Prometheus text-format runtime metrics from `src/core/metrics/`: per-upstream scheduler load and breaker state, global gateway totals over the last 24 hours (completed requests, success ratio, tokens, `sauron_gateway_output_tps_24h` and cost aggregated from `request_logs`, exposed as gauges), and process info (build version, uptime, Tokio worker/alive-task counts). It is **not** virtual-key authenticated: access uses the dedicated `metrics.token` setting via `Authorization: Bearer` or `x-api-key`, and an empty token disables the endpoint with 404. The token is managed through `PUT /api/settings` (`metrics.token`); each scrape builds a fresh `prometheus::Registry` and encodes it with `TextEncoder`.

### MCP gateway

`mcp_gateway/` serves the virtual-key-authenticated `/mcp/{name}` endpoint. It looks up the enabled `upstream_mcps` row by name (cached in `route_cache/`) and forwards Streamable HTTP traffic to its `url` with the configured headers plus the client MCP headers (`Mcp-Session-Id`, `MCP-Protocol-Version`, `Last-Event-ID`, `Accept`), preserving session headers and streaming JSON/SSE bodies in both directions. POST `tools/list` responses are filtered to the tools granted to the calling virtual key in `virtual_key_mcp_tools` (cached per key/upstream; nothing is visible without a grant); POST `tools/call` calls to ungranted tools are rejected locally with JSON-RPC `-32601`, and every `tools/call` (including local rejections) writes one `mcp_logs` row with HTTP/JSON-RPC/`isError` status and duration. Grants are managed through `/api/virtual-keys/{id}/mcp-tools`; deleting a key or upstream cascades, and replacing an upstream's tool map revokes grants for removed tools. Transport, non-2xx HTTP, body-read and stream failures update `upstream_mcps.last_error` (first error wins); a successful forward clears it, while JSON-RPC and tool `isError` failures do not. A client disconnect clears `last_error` like a successful forward, records no log error, and the success predicate treats a missing `tool_is_error` as non-error. GET and DELETE are forwarded without a log.

### Authentication

`src/api.rs::AuthChecker` has three exact levels — `Guest`, `User`, `Admin` (admin does not imply user). Tokens come from `Authorization: Bearer <token>` or the raw `x-api-key` header and are looked up in MemoryDB (`token:<sha256(token)>`); a miss falls back to an enabled virtual key, cached as `User` with `auth.token_ttl`. `POST /api/signin` verifies the admin credentials and caches an `Admin` token. Mutating or deleting a virtual key bumps the token generation and drops its cached token.

### Config

`config::load_file` deserializes `conf.yml` into `Config` (serde defaults + `validator`), then enforces: SSL requires `ssl_cert`/`ssl_key`, and `cache.type: redis` requires `cache.dsn`. It panics on failure (`check` relies on this). Changing a config option requires updating `sauron/src/config.rs`, `conf.yml` and `conf.schema.json` together.

### Database

PostgreSQL 18 via `docker-compose.yml`; the app user is created by `volume/postgres/init-app-user.sh` (deliberately no shebang — see the script). Migrations use `sea-orm-migration` in `migration/`; each is a module registered in `Migrator::migrations()`, named `m<YYYYMMDD>_<seq>_<description>.rs`. Since 1.0.0 the baseline `m20260924_000001_init.rs` is frozen: never edit it or any other applied migration. Every schema change ships as a new migration module for that release — editing an applied migration does not change an existing database anyway.

Tables: `settings`, `virtual_keys`, `upstream_llms`, `upstream_mcps`, `router_policies`, `virtual_key_router_policies`, `virtual_key_mcp_tools`, `request_logs` (enum `request_log_status`), `request_log_bodies`, `mcp_logs`, `usage_counters`, `scheduler_samples`. Entities in `src/core/entity/` use `actix-cloud-extra` macros (`#[entity_id]`, `#[entity_timestamp]`, `#[entity_behavior]`, `#[sea_orm::model]`). PostgreSQL has no unsigned integers: `Option<u32>` columns must be INT4 (`integer`/`integer_null`), not `unsigned_null`.

### Framework notes

`actix-cloud` re-exports `actix_web`, `tracing`, `tokio` and `config`, plus the `#[actix_cloud::main]` macro and logging/i18n/session/response helpers; prefer these re-exports over direct dependencies. `actix-cloud-extra` provides `HyUuid`, `Condition`/`PaginationParam`/`PageData`, and the entity macros.
