# Local development stack: PostgreSQL, the sauron service and the frontend dev
# server. Tilt watches the sources and rebuilds/reloads on change.

# PostgreSQL via docker compose; waits for the healthcheck in docker-compose.yml.
docker_compose('./docker-compose.yml', env_file='.env', wait=True)

# Backend: build, then (re)start the server. A failed build keeps the previous
# server running while Tilt surfaces the error.
local_resource(
    'sauron',
    cmd='make build',
    serve_cmd='make run',
    deps=[
        'Makefile',
        'sauron',
        'migration',
        'Cargo.toml',
        'Cargo.lock',
        'conf.yml',
    ],
    resource_deps=['postgres'],
    links=['http://localhost:8080'],
)

# Frontend dev server (Vite); source changes use HMR, dependency/config changes
# re-run `pnpm install` and restart the server.
local_resource(
    'frontend',
    cmd='pnpm install',
    serve_cmd='pnpm dev',
    dir='frontend',
    serve_dir='frontend',
    deps=[
        'frontend/package.json',
        'frontend/pnpm-lock.yaml',
        'frontend/vite.config.ts',
    ],
    links=['http://localhost:5173'],
)
