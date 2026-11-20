# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Overview

Sauron is an LLM gateway (an API gateway/proxy in front of LLM providers) written in Rust. It is in early development, but the backend is functional: CLI, config system, database migrations, admin bootstrap, and HTTP APIs for auth, settings, virtual keys and upstream LLMs all exist. The React frontend lives in `frontend/` and is served statically from `bin/assets` in production.

Workspace (edition 2024, resolver 2) with two crates:

- `sauron/` — the main service binary, built on the `actix-cloud` framework (actix-web 4)
- `migration/` — SeaORM migrations for PostgreSQL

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

`src/cmd/mod.rs::init` is shared by `run` and `admin`: it loads and validates the config, builds the i18n locale from `sauron/locales/`, connects to PostgreSQL and applies pending migrations (`src/db.rs` → `Migrator::up`), selects the cache backend (`memory` or `redis`) and builds the `GlobalState` (locale, logger, server handle, memory db).

`src/cmd/run.rs` additionally requires an initialized admin user: `SettingService::init_setting` fails when `admin.username`/`admin.password` are missing and creates the default `auth.token_ttl` (7 days) if absent. It then starts actix-web, mounting the router at `/api` and serving the SPA from `./assets` with an `index.html` fallback, plus security headers (HSTS when SSL is on), trace-id/real-ip/language middleware, tracing, and compression. It binds rustls when `listen.ssl` is set, otherwise plain TCP; `listen.worker = 0` means physical CPU count.

`src/cmd/admin.rs` implements `admin init`: hashes the password with Argon2 and stores `admin.username`/`admin.password` in the `settings` table.

### CLI

`src/main.rs` defines the clap CLI (`run` / `check` / `admin init`) with global `-c/--config`, `-v/--verbose`, `-q/--quiet`, `--log-json`. It sets up logging via `actix_cloud_extra::logger::start_logger`; `filter()` suppresses noisy framework log targets (h2, rustls, actix middleware). `SauronResponse` is generated into `OUT_DIR/response.rs` by `build.rs` and `include!`d here.

### HTTP/API layer

Each resource lives in `src/core/<resource>/` (currently `auth`, `router_policy`, `setting`, `virtual_key`, `upstream_llm`) with the same four-file split:

- `mod.rs` — request/response DTOs (`serde` + `validator`), response types built with `#[partial_entity(entity::Model)]`, module-level constants
- `api.rs` — actix handlers; extract `Json`/`Query` via `actix_web_validator`, call the service, map domain errors to responses, log and return with macros
- `service.rs` — business logic and a `thiserror` error enum; database access goes through the repo
- `repo.rs` — SeaORM queries; `#[default_repo(entity)]` from `actix-cloud-extra` generates `find`/`find_by_id`/`delete_all`/`delete`/`count` unless the same names are defined manually

Routes are registered in `src/core/mod.rs::new_api()` as `Router { path, route, checker }`. Admin-only routes use `new_admin_checker()`; `/signin` uses `new_guest_checker()`. Register literal paths such as `/virtual-keys/batch-delete` before `/virtual-keys/{id}` so they are not captured as ids.

Response helpers (`finish!`, `finish_ok!`, `finish_created!`, `finish_data!`, `finish_err!`) live in `src/api.rs`. Error codes come from `sauron/response/sauron.yml` (generated into `SauronResponse`); their message keys must also exist in `sauron/locales/en-US.yml` and `sauron/locales/zh-CN.yml`. Adding an API error therefore means updating all three files.

List endpoints follow a common shape: `PaginationParam` from the query string, `Condition::new_all().add_option(...).parse_sort_option(...).add_page(...)` in the service, and `PageData` in the response; only whitelisted sort columns are honored, with a default order when none is given. `q` search uses the `IlikeExpr` helpers (`src/core/mod.rs`) and is case-insensitive: whitespace separates OR groups, `+` joins adjacent terms with AND (spaces around `+` are ignored, runs of separators collapse), and `%`/`_`/`\` in each term are escaped; upstream LLM search also matches model ids (`model_schema` JSONB keys).

Router policy CEL expressions are evaluated with `model` and `headers` bound. The evaluation context also registers `random([[target, weight], ...])` (`src/core/cel.rs::random`, registered in `gateway/policy.rs::CelVariables::context`), which returns one target with probability proportional to its positive integer weights, e.g. `random([["a.model", 40], ["b.model", 50], ["c.model", 10]])`.

### Authentication

`src/api.rs::AuthChecker` implements three levels — `Guest`, `User`, `Admin` — matched exactly (admin does not imply user). Every request parses the token from the `Authorization: Bearer <token>` header, falling back to the raw `x-api-key` header used by Anthropic clients; `AuthService::check_token` looks the token up in the memory/Redis cache (key `token:<sha256(token)>`). On a cache miss it is treated as a virtual key: an enabled match is cached as `User` with the `auth.token_ttl` TTL. `POST /api/signin` verifies the admin credentials from `settings` and caches an `Admin` token. Updating, disabling, deleting or batch-deleting a virtual key invalidates its cached token so it stops authenticating immediately.

### Config pipeline

`config::load_file(path)` (src/config.rs) builds an `actix_cloud::config::Config` (the `config` crate) from the YAML file, deserializes into the typed `Config` (serde; defaults via `serde_inline_default` attributes and `Default` impls on the nested structs), runs `validator` checks (`#[validate(nested)]`, `length(min = 1)`, `range(min = 100)`), then applies an extra cross-field check: when `listen.ssl` is true, both `ssl_cert` and `ssl_key` must be set. It panics (rather than returning `Result`) on any failure — `check` relies on this behavior.

When adding or changing config options, update all three in sync:

- `sauron/src/config.rs` — struct fields, validation, defaults
- `conf.yml` — sample config; keep the `# (default: ...)` comments accurate
- `conf.schema.json` — editor JSON schema for `conf.yml` (referenced by its first line); include `default` values

### Database

- PostgreSQL 18 via `docker-compose.yml`. The image superuser is `postgres`; the low-privilege app user is created on first init by `volume/postgres/init-app-user.sh`, which deliberately has no shebang line (see comments in the script — bind-mount exec quirk). Don't "fix" this.
- Migrations use `sea-orm-migration` 2.0 (`sqlx-postgres`, `runtime-tokio-rustls`) in `migration/`. Each migration is a module registered in `Migrator::migrations()` (`migration/src/lib.rs`); naming: `m<YYYYMMDD>_<seq>_<description>.rs`. During early development the schema is still folded into `m20260924_000001_init.rs`; editing an already-applied init migration does not change an existing dev database — reset it (or apply the equivalent `ALTER`) to pick up schema changes.
- Tables: `settings` (uuid pk, unique `name`, text `value`, timestamps; stores admin credentials, `auth.token_ttl`, `cache.max_cel_items`), `virtual_keys` (uuid pk, unique `name` and `key`, `priority`, `enable`, timestamps), `upstream_llms` (uuid pk, unique `name`, `provider`, `base_url`, `api_key`, `idle_timeout` and `timeout` (positive, seconds), `enable`, nullable `last_error` (default `Unknown`), `model_schema` (JSON object text keyed by model id), timestamps), `router_policies` (uuid pk, unique `name`, unique `priority`, `model_schema` (JSON object text keyed by model id), CEL `condition` and `policy` strings, `enable` (default true), nullable `last_error` (default `Unknown`), timestamps), `virtual_key_router_policies` (uuid pk, `virtual_key_id` and `router_policy_id` foreign keys with cascade delete, unique pair, timestamps; authorizes a virtual key to use a router policy).
- Entities live in `src/core/entity/` and use `actix-cloud-extra` macros: `#[entity_id(HyUuid::new())]` (uuid primary keys), `#[entity_timestamp]` (fills `created_at`/`updated_at` on insert/update), `#[entity_behavior]`, and `#[sea_orm::model]` for `ModelEx` relation helpers. Enums stored in varchar columns use `DeriveActiveEnum` (e.g. `Provider` with lowercase values `openai`/`anthropic`, mirrored by serde).
- Postgres has no unsigned integers: SeaORM decodes `u32` through `i32`, so columns for `Option<u32>` fields must be `integer`/`integer_null` (INT4), not `unsigned_null` (which becomes `bigint`).

### Framework notes

`actix-cloud` re-exports `actix_web`, `tracing`, `tokio` and `config`, and provides the `#[actix_cloud::main]` macro plus logger, i18n, session and response helpers. Prefer these re-exports over adding direct dependencies. `actix-cloud-extra` provides `HyUuid`, pagination/sort helpers (`Condition`, `PaginationParam`, `PageData`) and the SeaORM macros above.
