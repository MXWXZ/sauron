# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Overview

Sauron is an LLM gateway (an API gateway/proxy in front of LLM providers) written in Rust. It exposes an admin API for managing virtual keys, upstream LLMs and CEL router policies, plus OpenAI/Anthropic-compatible gateway endpoints with routing, retry, request logging and body capture. The React frontend lives in `frontend/` and is served statically from `bin/assets` in production.

Workspace (edition 2024, resolver 2) with three crates:

- `sauron/` — the main service binary, built on the `actix-cloud` framework (actix-web 4)
- `migration/` — SeaORM migrations for PostgreSQL
- `nazgul/` — library crate implementing lossless-as-possible conversion between the OpenAI Chat Completions, OpenAI Responses and Anthropic Messages wire protocols (requests, responses, SSE streams, error bodies), reporting every unavoidable loss

## Project Conventions

- ⚠️ **IMPORTANT — no assumptions**: never make assumptions, pick defaults, or invent hypothetical scenarios for the user; whenever a question arises, ask the user and wait for their explicit answer.
- ⚠️ **IMPORTANT — session boundaries**: `frontend/` and the repo root are worked on in **separate sessions**. This session must **NEVER** modify, create, or delete any file under `frontend/` — no exceptions. Not for API changes, not for type fixes, not "just a small tweak". The frontend session handles that side exclusively; stop at the backend boundary and leave the frontend binding to the other session.
- Write code comments in English.
- Running and hot-reloading of services is managed by a separate Tilt instance the user controls (see root `Tiltfile`) — this applies to **all** services, present and future. After modifying service code (or the Tiltfile itself), only validate syntax/compilation; never run `tilt up`/`tilt down`/`tilt ci` and never manually start/restart/reload any service — Tilt's watch loop handles builds, restarts, and reloads. The Tiltfile starts Postgres via `docker_compose` and the backend as a `local_resource` that calls `make build` / `make run`, so those Makefile targets must keep working.
- Prefer mature, well-established libraries over reimplementing functionality yourself. However, introducing any new package/dependency requires the user's explicit approval first.
- Never write files outside the project directory and `/tmp`. Any temporary or test files created inside the project directory must be deleted after use.
- Never modify files via shell tools (`python`, `sed`, `awk`, `perl`, shell redirections, ...). All file creation and edits must go through the Write/Edit tools — scripted rewrites have repeatedly corrupted files (wrong insertion points, mangled blocks) and bypass read-before-edit safety checks.
- Git commits follow the Conventional Commits spec: `<type>(<scope>): <subject>` (e.g. `feat(kanzaki): ...`, `fix(aiwass): ...`, `chore: ...`), subject in English, imperative mood, no trailing period.

## Commands

Run from the repository root. Most workflows are wrapped by the `Makefile` (`make help` lists all targets):

- Build: `make build` (debug); `make build_release` for locked release builds
- Run the service: `make run` — builds, copies the binary plus `conf.yml`/`conf.schema.json` into `bin/`, then runs `./sauron run -v` from `bin/` with `RUST_BACKTRACE=1`
- Run without the Makefile: `cargo run -p sauron -- run` (`-d`/`--daemon` restarts on shutdown)
- Bootstrap the admin user (required before the first `run`): `cargo run -p sauron -- admin init <username> <password>`; add `-f` to overwrite an existing admin
- Validate a config file: `cargo run -p sauron -- check [-c conf.yml]` (`-c` defaults to `conf.yml`); it does not touch the database
- Test: `cargo test -p sauron`; single test: `cargo test -p sauron <test_name>`
- Lint: `make check` (`cargo clippy --all-features -- -D clippy::all` + `cargo fmt --all -- --check`)
- Start Postgres: `docker compose up -d postgres` (reads `.env`: `POSTGRES_USER`, `POSTGRES_PASSWORD`, `POSTGRES_DATABASE`, `POSTGRES_ADMIN_PASSWORD`, `TZ`)
- Redis is optional and not part of `docker-compose.yml`: set `cache.type: redis` and `cache.dsn` in `conf.yml` and point them at an external Redis if needed
- Do **not** run `make static` (builds `frontend/` via pnpm) — it writes under `frontend/`, which this session must never touch.

There is no migration CLI binary yet (`migration` is a library-only crate). Pending migrations are applied automatically by `db::init` whenever the service starts or `admin init` runs.

## Architecture

### Process startup

`src/cmd/mod.rs::init` is used by `run`: it loads and validates the config, builds the i18n locale from `sauron/locales/`, connects to PostgreSQL and applies pending migrations (`src/db.rs` → `Migrator::up`), selects the cache backend (`memory` or `redis`) and builds the `GlobalState` (locale, logger, server handle, memory db).

`src/cmd/run.rs` additionally requires an initialized admin user: `SettingService::init_setting` fails when `admin.username`/`admin.password` are missing and creates every missing runtime setting from `setting::DEFAULTS` (`auth.token_ttl`, `cache.max_cel_items`, `cache.max_request_body_buffer`, `request.log_data`, `request.session_ttl`). It then starts actix-web, mounting the admin API at `/api` and the gateway routes at the application root, serving the SPA from `./assets` with an `index.html` fallback, plus security headers (HSTS when SSL is on; the same headers apply to the admin API and the SPA), trace-id/real-ip/language middleware, request logging, tracing, and compression. It binds rustls when `listen.ssl` is set, otherwise plain TCP; `listen.worker = 0` means physical CPU count. Request bodies are capped at 128 MiB.

`src/cmd/admin.rs` implements `admin init`: it loads the config and connects the database directly (not through `cmd::init`), hashes the password with Argon2 and stores `admin.username`/`admin.password` in the `settings` table.

### CLI

`src/main.rs` defines the clap CLI (`run` / `check` / `admin init`) with global `-c/--config`, `-v/--verbose`, `-q/--quiet`, `--log-json`. It sets up logging via `actix_cloud_extra::logger::start_logger`; `filter()` suppresses noisy framework log targets (h2, rustls, tracing-actix-web, actix-files, actix-http h1, actix-web-validator). `SauronResponse` is generated into `OUT_DIR/response.rs` by `build.rs` and `include!`d here.

### HTTP/API layer

Each CRUD resource lives in `src/core/<resource>/` (currently `auth`, `router_policy`, `setting`, `virtual_key`, `upstream_llm`) with the same four-file split:

- `mod.rs` — request/response DTOs (`serde` + `validator`), response types, module-level constants
- `api.rs` — actix handlers; extract `Json`/`Query` via `actix_web_validator`, call the service, map domain errors to responses, log and return with macros
- `service.rs` — business logic and a `thiserror` error enum; database access goes through the repo
- `repo.rs` — SeaORM queries; `#[default_repo(entity)]` from `actix-cloud-extra` generates `find`/`find_by_id`/`delete_all`/`delete`/`count` unless the same names are defined manually

`gateway/`, `request_log/` and `route_cache/` are supporting modules with their own layout (routing/forwarding, request-log persistence and body capture, route caching) rather than CRUD resources.

Routes are registered in `src/core/mod.rs`. `new_api()` lists the `/api` routes as `Router { path, route, checker }`; admin-only routes use `new_admin_checker()`, `/signin` uses `new_guest_checker()`. `new_gateway_api()` registers the provider-compatible routes at the application root with `new_user_checker()`: every endpoint is mounted both as `/<provider>/<endpoint>` and `/<provider>/v1/<endpoint>`, and authenticated `/openai`/`/anthropic` fallbacks return a logged 404. Register literal paths such as `/virtual-keys/batch-delete` before `/virtual-keys/{id}` so they are not captured as ids.

`error_middleware` (`src/api.rs`) logs every request and drops 5xx bodies so internals are not exposed; responses carrying the `KeepErrorBody` marker (gateway responses) keep their body. `QsQueryConfig` uses non-strict parsing so repeated query keys work with both `enable[]=true` and `enable%5B%5D=true`.

Response helpers (`finish!`, `finish_ok!`, `finish_created!`, `finish_data!`, `finish_err!`) live in `src/api.rs`. Error codes come from `sauron/response/sauron.yml` (generated into `SauronResponse`); their message keys must also exist in `sauron/locales/en-US.yml` and `sauron/locales/zh-CN.yml`. Adding an API error therefore means updating all three files.

List endpoints follow a common shape: `PaginationParam` from the query string, `Condition::new_all().add_option(...).parse_sort_option(...).add_page(...)` in the service, and `PageData` in the response; only whitelisted sort columns are honored, with a default order when none is given. `q` search uses the `ilike_query`/`ilike_term`/`json_key_term_expr` helpers (`src/core/mod.rs`) and is case-insensitive: whitespace separates OR groups, `+` joins adjacent terms with AND (spaces around `+` are ignored, runs of separators collapse), and `%`/`_`/`\` in each term are escaped. Upstream LLM and router policy search also match model ids (`model_schema` JSONB keys).

Router policy CEL expressions are evaluated with `model` and `headers` bound. The evaluation context also registers `random([[target, weight], ...])` (`src/core/cel.rs::random`, registered in `gateway/policy.rs::CelVariables::context`), which returns one target with probability proportional to its positive integer weights, e.g. `random([["a.model", 40], ["b.model", 50], ["c.model", 10]])`.

### LLM gateway

`new_gateway_api()` mounts `/openai/models`, `/anthropic/models`, `/anthropic/messages`, `/openai/chat/completions` and `/openai/responses`; the request log middleware (`gateway::log_request`) is attached to each route inside the auth checker, so the `Request` extension is already populated and every logged gateway request has a virtual key. It creates the `request_logs` row, inserts a `RequestLogContext` used to record lifecycle timestamps, and enables body capture into `request_log_bodies` for POST requests when `request.log_data` is on. Each upstream declares the gateway endpoints it supports (`endpoints`; currently `openai.chat_completions`, `openai.responses` and `anthropic.messages`), uses `openai_base` for OpenAI endpoints and `anthropic_base` for Anthropic endpoints, and shares one `api_key`, `model_schema`, `pricing` and `quota` across them; a base is required only for a declared provider family. `core/conversion.rs` maps the requested endpoint to the upstream endpoint; upstreams that natively serve the client endpoint are never converted, otherwise nazgul converts Chat Completions / Responses / Anthropic Messages in both directions (Anthropic → Responses before Chat, Responses → Chat before Anthropic, Chat → Responses before Anthropic). It also owns the compatibility-first `nazgul::ConversionOptions`, the request-log loss payload and the `ConversionMode` planning/ordering helpers.

`gateway/api.rs::gateway_messages` parses the JSON body (`model`, `stream`) and resolves route candidates with `resolve_route`:

- A session route cache keyed by gateway endpoint, virtual key and SHA-256 of the session id (read from Claude Code/OpenCode/generic session headers or the Codex metadata header) is consulted first and its TTL refreshed. The cached route is reused only while its router policy is still authorized to the key, enabled and unmodified (a policy fingerprint covers priority, enable, condition, policy and conversion mode), and its upstream still supports the cached upstream endpoint and conversion under the policy's mode.
- Otherwise the enabled policies authorized to the virtual key are evaluated in ascending priority. `condition` must return `true`; `policy` returns `"reject"`, `"continue"`, a single target or a list of targets. Targets are `<upstream name>.<model id>` (replace the model) or `<upstream name>` (pass the client model through); invalid, missing and unusable targets are skipped. Each policy has a `conversion` mode: `never` only accepts upstreams that natively serve the endpoint, `native_first` (default) keeps native candidates before convertible ones while preserving the target order within each group, and `always` preserves the target order and converts whenever the endpoint is unsupported. The first policy with usable targets supplies the candidate list.

Request logs store `request_endpoint` (what the client called), `upstream_endpoint` (what was actually forwarded; equal for native routes) and `losses` (nazgul loss array from request/response/stream/error-body conversion, null when the attempt was lossless). The list API filters them through independent `request_endpoint[]` and `upstream_endpoint[]` parameters. The list response omits `session_id`, `user_agent`, `request_params`, `losses` and `stop_reason` from the root log and every retry log; those fields are only returned by the detail endpoint.

Every upstream gateway attempt records `last_error` in PostgreSQL plus a cache-only breaker state. Any actual upstream failure (non-2xx response, transport error, or mid-stream error) increments `failure_count`; once it exceeds `max_retry`, `cooldown_until` is set with exponential backoff (10s, 20s, 40s, …) capped at `max_cooldown`. A client disconnect only records `last_error`. Cooling upstreams are skipped by session-cache hits and policy targets like disabled ones, without changing `enable`. Any successful gateway request or successful admin test resets the state, as does a non-empty PATCH. The breaker state lives in the shared memory DB (Redis in production, process memory in dev), not in PostgreSQL, so a cache flush/restart can lose it; list/detail responses merge it into `failure_count`/`cooldown_until`.

Cost control (`core/billing/`, `core/upstream_limit.rs`) is separate from the breaker. Upstreams may declare `max_concurrency`, per-model `pricing` (input/output/cached-input prices per 1M tokens, with UTC weekday/time price periods) and daily/monthly `quota`; virtual keys may declare daily/monthly `quota` with `reject` (429) or `degrade` (use `degraded_priority`) behavior. Prices and quotas are decimal strings in the global `billing.currency` (runtime setting, default `CNY`); no currency conversion or built-in price catalog is provided, and an unpriced model costs zero. Price periods use start-inclusive/end-exclusive minute ranges, so `00:00-24:00` is a full day; `24:00` is also accepted for quota reset times as the end of the current day (next day 00:00), while period starts stay within `00:00-23:59`. Quota usage is accumulated into `usage_counters` on every completed attempt with a positive computed cost (upstream and virtual key, daily and monthly, using the configured reset schedule or 00:00/1st defaults) and read directly from PostgreSQL before routing. Quota enforcement is best-effort, not atomic: usage is recorded asynchronously after the response completes, so concurrent in-flight requests can all pass the pre-request check and overshoot a limit; the next request observes the accumulated usage. No quota reservation/rollback is implemented. When an upstream exceeds a period limit, routing sets a cache-only quota cooldown until the earliest reset and skips it like a disabled upstream; when no candidate remains, the gateway returns 429, while breaker cooldowns still produce model-not-found. A virtual key over quota is rejected with 429 or allowed through with its configured degraded **scheduler** priority; `degraded_priority` does not filter or reorder router policies or upstreams, and because the scheduler is still a placeholder it currently has no observable routing effect. The request-log `cost` and the list/detail `quota` expose current spending: `quota` merges the configured limits and schedules with the current usage, so each period carries `limit`, `used`, `reset_at` and its configuration (`reset`, plus `reset_day` for the monthly period, and `over_limit`/`degraded_priority` for virtual keys); a period without a configured limit still reports `used`, with `limit`, `reset`/`reset_day` and `reset_at` null. Self-tests bypass all quota checks and are not counted. `max_concurrency` is only passed to the scheduler; real concurrency queuing is not implemented yet, so the gateway neither skips nor rejects on concurrency. Admin reset endpoints (`POST /api/upstream-llms/{id}/reset-usage` and `POST /api/virtual-keys/{id}/reset-usage`) zero the current daily/monthly counters; an upstream reset also clears its quota cooldown, while breaker state, `last_error`, historical usage rows and request logs are left untouched. Changing a quota or reset schedule re-initializes the current period from `request_logs.cost`; enabling a quota does not rewrite historical periods.

Candidates are forwarded in order, retrying the next one when an attempt fails (including non-success upstream responses and output conversion failures). `gateway/upstream.rs` creates a fresh reqwest client per request using the upstream `idle_timeout` (read timeout between chunks) and `timeout` (total request time), converts the request body with nazgul when the route is non-native, rewrites the model in the payload, forwards only protocol headers (`anthropic-version`, `anthropic-beta`, selected by the upstream endpoint; a default Anthropic version is added for converted requests) and maps errors to the client endpoint's error envelope. Buffered responses and non-2xx error bodies are converted back to the client protocol; converted SSE streams run through `nazgul::StreamConverter`, and per-chunk usage is still parsed from the raw upstream protocol (Chat Completions, Responses or Anthropic) before conversion. Input conversion failures are reported as 400 without touching the upstream breaker; transport and output conversion failures count as upstream failures. OpenAI Chat Completions streaming requests get `stream_options.include_usage` forced, and the extra usage-only chunk is filtered only for native Chat streams (converters consume it to map usage). The scheduler (`gateway/scheduler.rs`) receives a `ScheduleRequest` with the effective priority, upstream id and `max_concurrency` but still wakes every request on enqueue — a placeholder for real concurrency queuing and priority scheduling. Every attempt has its own request log with its conversion losses, retries are chained through `parent_id`, and the route that succeeded is cached in the session.

`route_cache/` caches the authorized policy ids of a virtual key, policy rows and upstream rows (including negative entries for missing/disabled rows) under per-namespace generation counters, so a concurrent invalidation cannot be overwritten by a stale cache fill.

### Authentication

`src/api.rs::AuthChecker` implements three levels — `Guest`, `User`, `Admin` — matched exactly (admin does not imply user). Every request parses the token from the `Authorization: Bearer <token>` header, falling back to the raw `x-api-key` header used by Anthropic clients; `AuthService::check_token` looks the token up in the memory/Redis cache (key `token:<sha256(token)>`). On a cache miss it is treated as a virtual key: an enabled match is cached as `User` with the `auth.token_ttl` TTL, guarded by a token-cache generation. `POST /api/signin` verifies the admin credentials from `settings` and caches an `Admin` token. Updating, disabling, deleting or batch-deleting a virtual key bumps the generation and drops the cached token, so it stops authenticating immediately.

### Config pipeline

`config::load_file(path)` (src/config.rs) builds an `actix_cloud::config::Config` (the `config` crate) from the YAML file, deserializes into the typed `Config` (serde; defaults via `#[serde(default)]` on the nested structs and their `Default` impls), runs `validator` checks (`#[validate(nested)]`, `length(min = 1)`, `range(min = 1024)` for `cache.max_size`), then applies extra cross-field checks: when `listen.ssl` is true, both `ssl_cert` and `ssl_key` must be set; when `cache.type` is `redis`, `cache.dsn` must be set. It panics (rather than returning `Result`) on any failure — `check` relies on this behavior.

When adding or changing config options, update all three in sync:

- `sauron/src/config.rs` — struct fields, validation, defaults
- `conf.yml` — sample config; keep the `# (default: ...)` comments accurate
- `conf.schema.json` — editor JSON schema for `conf.yml` (referenced by its first line); include `default` values

### Database

- PostgreSQL 18 via `docker-compose.yml`. The image superuser is `postgres`; the low-privilege app user is created on first init by `volume/postgres/init-app-user.sh`, which deliberately has no shebang line (see comments in the script — bind-mount exec quirk). Don't "fix" this.
- Migrations use `sea-orm-migration` 2.0 (`sqlx-postgres`, `runtime-tokio-rustls`) in `migration/`. Each migration is a module registered in `Migrator::migrations()` (`migration/src/lib.rs`); naming: `m<YYYYMMDD>_<seq>_<description>.rs`. During early development the schema is still folded into `m20260924_000001_init.rs`; editing an already-applied init migration does not change an existing dev database — reset it (or apply the equivalent `ALTER`) to pick up schema changes.
- Tables:
  - `settings` — uuid pk, unique `name`, string `value`, timestamps; stores `admin.username`, `admin.password`, `auth.token_ttl`, `cache.max_cel_items`, `cache.max_request_body_buffer`, `request.log_data`, `request.session_ttl` and `billing.currency`.
  - `virtual_keys` — uuid pk, unique `name` and `key`, `priority`, `quota` (JSONB daily/monthly limits, over-limit action and degraded priority), `enable`, timestamps.
  - `upstream_llms` — uuid pk, unique `name`, `endpoints` (JSONB array of supported gateway endpoint ids; one upstream may mix providers), `openai_base` (base URL of OpenAI endpoints, required when one is declared), `anthropic_base` (base URL of the Anthropic endpoint, required when it is declared), `api_key`, positive `idle_timeout`/`timeout` (seconds), `max_concurrency` (passed to the scheduler; `0` = unlimited), `pricing` (JSONB per-model prices and UTC price periods), `quota` (JSONB daily/monthly limits), `max_retry` (consecutive failures before cooldown), `max_cooldown` (backoff cap in seconds), `enable`, nullable `last_error` (default `Unknown`), `model_schema` (JSONB object keyed by model id), timestamps. The runtime `failure_count`/`cooldown_until` breaker state and the quota cooldown are cache-only, not stored here.
  - `router_policies` — uuid pk, unique `name`, unique `priority`, `model_schema` (JSONB object keyed by model id), CEL `condition` and `policy` strings, `conversion` (`never`/`native_first`/`always`, default `native_first`), `enable` (default true), nullable `last_error` (default `Unknown`), timestamps.
  - `virtual_key_router_policies` — uuid pk, `virtual_key_id` and `router_policy_id` foreign keys with cascade delete, unique pair, timestamps; authorizes a virtual key to use a router policy.
  - `request_logs` — uuid pk, nullable `parent_id` (FK to the previous retry, cascade delete), virtual key id/name, session/model/request-endpoint/upstream-endpoint fields, nullable `losses` JSONB, lifecycle `status` (PostgreSQL enum `request_log_status`: created → queued → awaked → sent → outputting → completed), timing columns, token usage, nullable `cost` (`numeric(20,9)`, this attempt's cost in the global currency), status code/error, database-generated `total_tokens` (`input_tokens + output_tokens`) and `total_ms` (sum of the non-null `_ms` stages), timestamps.
  - `request_log_bodies` — uuid pk, unique `request_log_id` FK with cascade delete, `request_body`/`response_body` text, timestamps.
  - `usage_counters` — uuid pk, `scope` (`upstream`/`virtual_key`), `scope_id`, `period` (`daily`/`monthly`), `period_start`, accumulated `amount` (`numeric(20,9)`) in the global currency, timestamps; unique on `(scope, scope_id, period, period_start)`.
- Entities live in `src/core/entity/` and use `actix-cloud-extra` macros: `#[entity_id(HyUuid::new())]` (uuid primary keys), `#[entity_timestamp]` (fills `created_at`/`updated_at` on insert/update), `#[entity_behavior]`, and `#[sea_orm::model]`. The remaining PostgreSQL enum type is `request_log_status`, mapped with `DeriveActiveEnum` (`request_logs::Status`); `Provider` is now a plain serde enum describing the endpoint protocol family.
- Postgres has no unsigned integers: SeaORM decodes `u32` through `i32`, so columns for `Option<u32>` fields must be `integer`/`integer_null` (INT4), not `unsigned_null` (which becomes `bigint`).

### Framework notes

`actix-cloud` re-exports `actix_web`, `tracing`, `tokio` and `config`, and provides the `#[actix_cloud::main]` macro plus logger, i18n, session and response helpers. Prefer these re-exports over adding direct dependencies. `actix-cloud-extra` provides `HyUuid`, pagination/sort helpers (`Condition`, `PaginationParam`, `PageData`) and the SeaORM macros above.
