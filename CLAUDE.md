# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Overview

Sauron is an LLM gateway (an API gateway/proxy in front of LLM providers) written in Rust. It is in early development: the CLI, config system and database migrations exist, while the HTTP service itself (`cmd/run.rs`) is still a stub.

Workspace (edition 2024, resolver 2) with two crates:

- `sauron/` — the main service binary, built on the `actix-cloud` framework (actix-web 4)
- `migration/` — SeaORM migrations for PostgreSQL

## Project Conventions

- ⚠️ **IMPORTANT — no assumptions**: never make assumptions, pick defaults, or invent hypothetical scenarios for the user; whenever a question arises, ask the user and wait for their explicit answer.
- ⚠️ **IMPORTANT — session boundaries**: `frontend/` and the repo root are worked on in **separate sessions**. This session must **NEVER** modify, create, or delete any file under `frontend/` — no exceptions. Not for API changes, not for type fixes, not "just a small tweak". The frontend session handles that side exclusively; stop at the backend boundary and leave the frontend binding to the other session.
- Write code comments in English. Run the `/simplify` skill after code changes only for large features or multi-file changes; small, single-file changes do not need it.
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
- Validate a config file: `cargo run -p sauron -- check [-c conf.yml]` (`-c` defaults to `conf.yml`)
- Test: `cargo test -p sauron`; single test: `cargo test -p sauron <test_name>`
- Lint: `make check` (`cargo clippy --all-features -- -D clippy::all` + `cargo fmt --all -- --check`)
- Start Postgres: `docker compose up -d postgres` (reads `.env`: `POSTGRES_USER`, `POSTGRES_PASSWORD`, `POSTGRES_DATABASE`, `POSTGRES_ADMIN_PASSWORD`, `TZ`)
- Do **not** run `make static` (builds `frontend/` via pnpm) — it writes under `frontend/`, which this session must never touch.

There is no migration CLI binary yet (`migration` is a library-only crate), so migrations cannot be run via `cargo run -p migration`.

## Architecture

### sauron crate

- `src/main.rs` — clap CLI (`Cli`) with global flags `-c/--config`, `-v/--verbose`, `-q/--quiet`, `--log-json` and subcommands `run` / `check`. Sets up logging via `actix_cloud_extra::logger::start_logger`; `filter()` suppresses noisy framework log targets (h2, rustls, actix middleware). Entry point uses the `#[actix_cloud::main]` macro.
- `src/cmd/run.rs` — service entrypoint (currently empty stub).
- `src/cmd/check.rs` — loads and validates the config file; prints `Config file ... valid`.
- `src/config.rs` — typed config: `Config` with nested `ConfigDatabase`, `ConfigCache` (`CacheType::Memory`/`Redis`), `ConfigListen`, `ConfigProxy`.

### Config pipeline

`config::load_file(path)` (src/config.rs) builds an `actix_cloud::config::Config` (the `config` crate) from the YAML file, deserializes into the typed `Config` (serde; defaults via `serde_inline_default` attributes and `Default` impls on the nested structs), runs `validator` checks (`#[validate(nested)]`, `length(min = 1)`, `range(min = 100)`), then applies an extra cross-field check: when `listen.ssl` is true, both `ssl_cert` and `ssl_key` must be set. It panics (rather than returning `Result`) on any failure — `check` relies on this behavior.

When adding or changing config options, update all three in sync:

- `sauron/src/config.rs` — struct fields, validation, defaults
- `conf.yml` — sample config; keep the `# (default: ...)` comments accurate
- `conf.schema.json` — editor JSON schema for `conf.yml` (referenced by its first line); include `default` values

### Database

- PostgreSQL 18 via `docker-compose.yml`. The image superuser is `postgres`; the low-privilege app user is created on first init by `volume/postgres/init-app-user.sh`, which deliberately has no shebang line (see comments in the script — bind-mount exec quirk). Don't "fix" this.
- Migrations use `sea-orm-migration` 2.0 (`sqlx-postgres`, `runtime-tokio-rustls`) in `migration/`. Each migration is a module registered in `Migrator::migrations()` (`migration/src/lib.rs`); naming: `m<YYYYMMDD>_<seq>_<description>.rs`.
- Existing table: `settings` — uuid primary key, unique `name` (256 chars), text `value`, timestamp-with-time-zone `created_at`/`updated_at`.

### Framework notes

`actix-cloud` re-exports `actix_web`, `tracing`, `tokio`, `config` and `anyhow`, and provides the `#[actix_cloud::main]` macro plus logger, i18n, session and response helpers. Prefer these re-exports over adding direct dependencies.
