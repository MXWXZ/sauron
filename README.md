# Sauron

[![license](https://img.shields.io/github/license/MXWXZ/sauron?style=flat-square)](LICENSE)
![rust](https://img.shields.io/badge/rust-1.100%2B-orange?style=flat-square)
![GitHub last commit](https://img.shields.io/github/last-commit/MXWXZ/sauron?style=flat-square)

**English** | [简体中文](README_CN.md)

Sauron is a self-hosted LLM gateway and MCP proxy. It provides OpenAI Chat Completions, OpenAI Responses and Anthropic Messages compatible endpoints, routes requests across upstream providers, and ships with a web admin UI for virtual keys, routing policies, quotas, logs and statistics.

## Requirements

- Docker with Compose v2 (production deployment), or Rust 1.100+ and Node.js/pnpm for local development.
- PostgreSQL 18.
- Redis 8 when running more than one instance. A single instance can use the in-memory cache instead.

## Quick start (production)

1. Edit `.env.prod` and `conf.prod.yml`, keeping the PostgreSQL and Redis credentials in both files in sync. Percent-encode URL-special characters in the DSNs (`@` → `%40`) and make the config readable by the container user:

   ```sh
   chmod 644 conf.prod.yml
   ```

   Change every `changeme` value, including `ADMIN_PASSWORD`, `POSTGRES_PASSWORD`, `POSTGRES_ADMIN_PASSWORD` and `REDIS_PASSWORD`.

2. Build the image and start the stack:

   ```sh
   docker build -t sauron:latest .
   # add --platform linux/amd64 when the server architecture differs
   docker compose --env-file .env.prod -f docker-compose.prod.yml up -d
   ```

   The `admin-init` service applies migrations and creates the admin user from `ADMIN_USERNAME` / `ADMIN_PASSWORD`.

3. Open `http://<host>:8080` and sign in.

nginx serves plain HTTP on port 8080. Put a TLS-terminating reverse proxy in front of it for public deployments.

## Usage

### Admin UI and API

The admin UI is served at `/`. The admin API is under `/api` and uses a `{ "code", "message", "data" }` response envelope. To obtain an admin token:

```sh
curl -s -X POST http://localhost:8080/api/signin \
  -H 'content-type: application/json' \
  -d '{"username":"root","password":"changeme"}'

curl -s http://localhost:8080/api/settings \
  -H "Authorization: Bearer $ADMIN_TOKEN"
```

Admin tokens work only with `/api`. The gateway uses virtual keys, created in the admin UI, through either `Authorization: Bearer <virtual-key>` or the `x-api-key` header.

### LLM gateway

| Method | Path | Protocol |
| ------ | ---- | -------- |
| `GET` | `/openai/models`, `/openai/v1/models` | OpenAI model list |
| `POST` | `/openai/chat/completions`, `/openai/v1/chat/completions` | OpenAI Chat Completions |
| `POST` | `/openai/responses`, `/openai/v1/responses` | OpenAI Responses |
| `GET` | `/anthropic/models`, `/anthropic/v1/models` | Anthropic model list |
| `POST` | `/anthropic/messages`, `/anthropic/v1/messages` | Anthropic Messages |

Example:

```sh
curl -s http://localhost:8080/openai/v1/chat/completions \
  -H "Authorization: Bearer $SAURON_KEY" \
  -H 'content-type: application/json' \
  -d '{
    "model": "gpt-4o-mini",
    "messages": [{"role": "user", "content": "Hello"}]
  }'
```

OpenAI-compatible clients can use `http://<host>:8080/openai/v1` as the base URL; Anthropic clients can use `http://<host>:8080/anthropic`. Streaming and protocol conversion are handled automatically.

### MCP gateway

Streamable HTTP MCP servers are proxied at `/mcp/{name}` (GET, POST and DELETE). A virtual key only sees and calls the MCP tools granted to it in the admin UI.

## Configuration

The service reads `conf.yml`; `-c/--config` selects another file and `conf.schema.json` provides editor validation. Invalid configuration makes startup fail.

| Option | Default | Description |
| ------ | ------- | ----------- |
| `database.dsn` | required | PostgreSQL DSN. |
| `cache.type` | `memory` | `memory` or `redis`. |
| `cache.dsn` | — | Redis DSN; required when `cache.type` is `redis`. |
| `cache.max_size` | `134217728` | In-memory cache limit in bytes; ignored by Redis. |
| `listen.address` | `127.0.0.1:8080` | Listen address. |
| `listen.worker` | `0` | Number of web workers; `0` uses the number of physical cores. |
| `listen.ssl` | `false` | Enable TLS for the service itself. |
| `listen.ssl_cert` | — | Certificate path; required when `listen.ssl` is true. |
| `listen.ssl_key` | — | Private key path; required when `listen.ssl` is true. |
| `proxy.enable` | `false` | Trust a reverse proxy for the client address. |
| `proxy.ip_header` | `X-Real-IP` | Header carrying the client IP. |
| `proxy.port_header` | — | Optional header carrying the client port. |
| `lang` | `en-US` | Default server message language (`en-US`, `zh-CN`). |

### Runtime settings

Administrators can change these in the admin UI or with `PUT /api/settings`:

| Setting | Default | Description |
| ------- | ------- | ----------- |
| `auth.token_ttl` | `604800` | Admin/user token TTL in seconds (minimum 60). |
| `cache.max_cel_items` | `1024` | Maximum number of compiled CEL programs. |
| `cache.max_request_body_buffer` | `4194304` | Maximum buffered request body in bytes; must be smaller than `cache.max_size`. |
| `request.log_data` | `false` | Capture request/response bodies in `request_log_bodies`. |
| `request.session_ttl` | `604800` | Session route cache TTL in seconds (minimum 60). |
| `billing.currency` | `CNY` | Currency label used for prices, quotas and statistics. |

`flush_cache: true` flushes the whole cache, including tokens and transient routing state.

## Development

```sh
docker compose up -d postgres
cargo run -p sauron -- admin init root changeme
make run
```

`make run` builds the backend, copies it and `conf.yml` into `bin/`, and starts the service. The Vite dev server in `frontend/` provides the admin UI during development; `tilt up` starts PostgreSQL, the backend and the frontend together.

```sh
make check           # clippy -D clippy::all + cargo fmt --check
cargo test -p sauron # unit tests
cargo run -p sauron -- check -c conf.yml  # validate a config file
```

## Production operations

The production compose stack runs PostgreSQL, Redis, two gateway instances and nginx.

### Updating

Build or pull the new image, keep the tag in `SAURON_IMAGE`, then run:

```sh
./update.sh
```

The script applies migrations and rolls the instances one at a time: it drains an instance in nginx, waits for in-flight requests, recreates the container, waits for its health check, and puts it back into rotation. In-flight requests are allowed up to 3600 seconds by default; override with `DRAIN_TIMEOUT_SECONDS=<seconds> ./update.sh`.

### Common operations

```sh
# status and logs
docker compose --env-file .env.prod -f docker-compose.prod.yml ps
docker compose --env-file .env.prod -f docker-compose.prod.yml logs -f sauron-1

# rotate the admin password
docker compose --env-file .env.prod -f docker-compose.prod.yml \
  run --rm --no-deps sauron-1 admin init <username> <password> -f

# back up PostgreSQL
docker compose --env-file .env.prod -f docker-compose.prod.yml exec postgres \
  pg_dump -U sauron sauron > sauron.sql
```

## License

Sauron is licensed under the GNU General Public License v3.0. See [LICENSE](LICENSE).
