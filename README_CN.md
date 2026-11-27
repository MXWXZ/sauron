# Sauron

[![license](https://img.shields.io/github/license/MXWXZ/sauron?style=flat-square)](LICENSE)
![rust](https://img.shields.io/badge/rust-1.100%2B-orange?style=flat-square)
![GitHub last commit](https://img.shields.io/github/last-commit/MXWXZ/sauron?style=flat-square)

[English](README.md) | **简体中文**

Sauron 是一个自托管的 LLM 网关与 MCP 代理。它提供与 OpenAI Chat Completions、OpenAI Responses 和 Anthropic Messages 兼容的接口，将请求路由到不同上游，并内置管理后台用于管理虚拟密钥、路由策略、配额、日志和统计。

## 环境要求

- Docker 与 Compose v2（生产部署），或 Rust 1.100+ 与 Node.js/pnpm（本地开发）。
- PostgreSQL 18。
- 多实例部署需要 Redis 8；单实例可以使用内存缓存。

## 快速开始（生产环境）

1. 编辑 `.env.prod` 与 `conf.prod.yml`，确保两个文件中的 PostgreSQL/Redis 凭据一致。DSN 中的 URL 特殊字符需要百分号编码（`@` → `%40`），并让容器用户可读配置：

   ```sh
   chmod 644 conf.prod.yml
   ```

   修改所有 `changeme`，包括 `ADMIN_PASSWORD`、`POSTGRES_PASSWORD`、`POSTGRES_ADMIN_PASSWORD` 和 `REDIS_PASSWORD`。

2. 构建镜像并启动：

   ```sh
   docker build -t sauron:latest .
   # 服务器架构不同时添加 --platform linux/amd64
   docker compose --env-file .env.prod -f docker-compose.prod.yml up -d
   ```

   `admin-init` 服务会应用数据库迁移，并依据 `ADMIN_USERNAME` / `ADMIN_PASSWORD` 创建管理员。

3. 打开 `http://<host>:8080` 登录。

nginx 在 8080 端口提供明文 HTTP。公网部署请在前置反向代理上终止 TLS。

## 使用

### 管理后台与 API

管理后台位于 `/`。管理 API 位于 `/api`，响应统一为 `{ "code", "message", "data" }` 结构。获取管理员令牌：

```sh
curl -s -X POST http://localhost:8080/api/signin \
  -H 'content-type: application/json' \
  -d '{"username":"root","password":"changeme"}'

curl -s http://localhost:8080/api/settings \
  -H "Authorization: Bearer $ADMIN_TOKEN"
```

管理员令牌只能访问 `/api`。网关使用管理后台创建的虚拟密钥，通过 `Authorization: Bearer <virtual-key>` 或 `x-api-key` 请求头传递。

### LLM 网关

| 方法 | 路径 | 协议 |
| ---- | ---- | ---- |
| `GET` | `/openai/models`、`/openai/v1/models` | OpenAI 模型列表 |
| `POST` | `/openai/chat/completions`、`/openai/v1/chat/completions` | OpenAI Chat Completions |
| `POST` | `/openai/responses`、`/openai/v1/responses` | OpenAI Responses |
| `GET` | `/anthropic/models`、`/anthropic/v1/models` | Anthropic 模型列表 |
| `POST` | `/anthropic/messages`、`/anthropic/v1/messages` | Anthropic Messages |

示例：

```sh
curl -s http://localhost:8080/openai/v1/chat/completions \
  -H "Authorization: Bearer $SAURON_KEY" \
  -H 'content-type: application/json' \
  -d '{
    "model": "gpt-4o-mini",
    "messages": [{"role": "user", "content": "Hello"}]
  }'
```

OpenAI 兼容客户端可将 base URL 设为 `http://<host>:8080/openai/v1`；Anthropic 客户端可设为 `http://<host>:8080/anthropic`。流式响应和协议转换会自动处理。

### MCP 网关

Sauron 在 `/mcp/{name}` 代理 Streamable HTTP MCP 服务器（支持 GET、POST 和 DELETE）。虚拟密钥只能看到并调用管理后台中授予它的 MCP 工具。

## 配置

服务读取 `conf.yml`；`-c/--config` 可指定其他文件，`conf.schema.json` 提供编辑器校验。配置非法时启动会失败。

| 配置项 | 默认值 | 说明 |
| ------ | ------ | ---- |
| `database.dsn` | 必填 | PostgreSQL DSN。 |
| `cache.type` | `memory` | `memory` 或 `redis`。 |
| `cache.dsn` | — | Redis DSN；`cache.type` 为 `redis` 时必填。 |
| `cache.max_size` | `134217728` | 内存缓存上限（字节）；Redis 不使用。 |
| `listen.address` | `127.0.0.1:8080` | 监听地址。 |
| `listen.worker` | `0` | Web worker 数量；`0` 表示使用物理核心数。 |
| `listen.ssl` | `false` | 是否为服务本身启用 TLS。 |
| `listen.ssl_cert` | — | 证书路径；`listen.ssl` 为 true 时必填。 |
| `listen.ssl_key` | — | 私钥路径；`listen.ssl` 为 true 时必填。 |
| `proxy.enable` | `false` | 是否信任反向代理提供的客户端地址。 |
| `proxy.ip_header` | `X-Real-IP` | 携带客户端 IP 的请求头。 |
| `proxy.port_header` | — | 可选的客户端端口请求头。 |
| `lang` | `en-US` | 服务端消息默认语言（`en-US`、`zh-CN`）。 |

### 运行时设置

管理员可以在管理后台或通过 `PUT /api/settings` 修改：

| 设置 | 默认值 | 说明 |
| ---- | ------ | ---- |
| `auth.token_ttl` | `604800` | 管理员/用户令牌 TTL（秒，最小 60）。 |
| `cache.max_cel_items` | `1024` | 编译后 CEL 程序的最大缓存数量。 |
| `cache.max_request_body_buffer` | `4194304` | 请求体最大缓冲字节数；必须小于 `cache.max_size`。 |
| `request.log_data` | `false` | 是否在 `request_log_bodies` 中记录请求/响应体。 |
| `request.session_ttl` | `604800` | 会话路由缓存 TTL（秒，最小 60）。 |
| `billing.currency` | `CNY` | 价格、配额和统计使用的货币标签。 |

`flush_cache: true` 会清空整个缓存，包括令牌和临时路由状态。

## 本地开发

```sh
docker compose up -d postgres
cargo run -p sauron -- admin init root changeme
make run
```

`make run` 会编译后端，将二进制和 `conf.yml` 复制到 `bin/` 并启动服务。开发时的管理后台由 `frontend/` 下的 Vite 开发服务器提供；`tilt up` 会同时启动 PostgreSQL、后端和前端。

```sh
make check           # clippy -D clippy::all + cargo fmt --check
cargo test -p sauron # 单元测试
cargo run -p sauron -- check -c conf.yml  # 校验配置文件
```

## 生产运维

生产 compose 栈包含 PostgreSQL、Redis、两个网关实例和 nginx。

### 更新

构建或拉取新镜像，保持 `SAURON_IMAGE` 指向新标签，然后运行：

```sh
./update.sh
```

脚本会应用数据库迁移，并逐个滚动实例：在 nginx 中将实例摘除，等待在途请求完成，重建容器，等待健康检查通过，再放回负载均衡。在途请求默认最多等待 3600 秒，可通过 `DRAIN_TIMEOUT_SECONDS=<seconds> ./update.sh` 覆盖。

### 常用操作

```sh
# 状态与日志
docker compose --env-file .env.prod -f docker-compose.prod.yml ps
docker compose --env-file .env.prod -f docker-compose.prod.yml logs -f sauron-1

# 重置管理员密码
docker compose --env-file .env.prod -f docker-compose.prod.yml \
  run --rm --no-deps sauron-1 admin init <username> <password> -f

# 备份 PostgreSQL
docker compose --env-file .env.prod -f docker-compose.prod.yml exec postgres \
  pg_dump -U sauron sauron > sauron.sql
```

## 许可证

Sauron 使用 GNU General Public License v3.0 许可证，详见 [LICENSE](LICENSE)。
