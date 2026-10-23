# Local development stack for sauron.
#
# `tilt up` starts PostgreSQL and Redis (docker compose), the sauron service
# and the frontend dev server. Tilt watches the sources and restarts/reloads
# resources on change.

# PostgreSQL and Redis via docker compose. Reads variables from .env and waits
# for the healthchecks defined in docker-compose.yml before dependents start.
docker_compose('./docker-compose.yml', env_file='.env', wait=True)

# sauron backend: build, then (re)start the server. If the build fails, the
# previously running server keeps serving while Tilt surfaces the error.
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
    resource_deps=['postgres', 'redis'],
    links=['http://localhost:8080'],
)

# Frontend dev server (Vite) from frontend/. Only files that require a dev
# server restart are watched: source changes are handled by Vite HMR, while
# dependency and config changes re-run `pnpm install` and restart the server.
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
