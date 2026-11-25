#!/usr/bin/env bash
#
# Rolling update for the production stack.
#
# For each instance:
#   1. mark it `down` in the nginx upstream and reload: nginx stops sending
#      new requests to it;
#   2. wait until all old nginx workers have exited: requests that were
#      already in flight (LLM streams can be slow) run to completion, so the
#      container is never stopped under them;
#   3. stop and recreate the container, wait until it is healthy;
#   4. mark it up again and reload nginx.
#
# Build or pull the new image before running this script; it does not build.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"

COMPOSE_FILE=docker-compose.prod.yml
ENV_FILE=.env.prod
UPSTREAM_DIR=volume/nginx/upstream.d
HEALTH_TIMEOUT_SECONDS=180
# Time for nginx to spawn new workers and put the old ones into graceful
# shutdown after a reload.
NGINX_HANDOVER_SECONDS=3
# Longest time to wait for in-flight requests on one instance.
DRAIN_TIMEOUT_SECONDS=${DRAIN_TIMEOUT_SECONDS:-3600}

if [[ ! -f "$ENV_FILE" ]]; then
    echo "missing $ENV_FILE" >&2
    exit 1
fi
if [[ ! -d "$UPSTREAM_DIR" ]]; then
    echo "missing $UPSTREAM_DIR" >&2
    exit 1
fi

compose() {
    docker compose --env-file "$ENV_FILE" -f "$COMPOSE_FILE" "$@"
}

# Toggle one instance in the nginx upstream. The container mounts
# $UPSTREAM_DIR read-only and includes every *.conf from it.
set_upstream() {
    local service=$1 state=$2 file
    file="$UPSTREAM_DIR/$service.conf"
    case "$state" in
        up)
            printf 'server %s:8080 resolve max_fails=1 fail_timeout=10s;\n' "$service" > "$file.tmp"
            ;;
        down)
            printf 'server %s:8080 down;\n' "$service" > "$file.tmp"
            ;;
        *)
            echo "invalid upstream state: $state" >&2
            return 1
            ;;
    esac
    mv "$file.tmp" "$file"
}

reload_nginx() {
    compose exec -T nginx nginx -t || return 1
    compose exec -T nginx nginx -s reload || return 1
}

nginx_workers() {
    compose exec -T nginx ps -o pid,args
}

# Wait until no nginx worker is in graceful shutdown, i.e. every request
# that was in flight when nginx was reloaded has finished.
wait_nginx_drained() {
    local service=$1
    local deadline=$((SECONDS + DRAIN_TIMEOUT_SECONDS))
    local workers

    while ((SECONDS < deadline)); do
        if ! workers=$(nginx_workers); then
            echo "cannot list nginx workers" >&2
            return 1
        fi
        if ! grep -q 'worker process is shutting down' <<<"$workers"; then
            return 0
        fi
        sleep 2
    done

    echo "timed out after ${DRAIN_TIMEOUT_SECONDS}s waiting for in-flight requests on $service" >&2
    return 1
}

wait_healthy() {
    local service=$1
    local deadline=$((SECONDS + HEALTH_TIMEOUT_SECONDS))
    local container_id status

    while ((SECONDS < deadline)); do
        container_id=$(compose ps -q "$service" 2>/dev/null || true)
        if [[ -n "$container_id" ]]; then
            status=$(docker inspect --format \
                '{{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}' \
                "$container_id" 2>/dev/null || true)
            if [[ "$status" == "healthy" ]]; then
                return 0
            fi
            if [[ "$status" == "exited" || "$status" == "dead" ]]; then
                echo "service $service exited before becoming healthy" >&2
                return 1
            fi
        fi
        sleep 2
    done

    echo "timed out waiting for $service to become healthy" >&2
    return 1
}

drain() {
    local service=$1

    echo "==> draining $service (waiting for in-flight requests to finish)"
    set_upstream "$service" down
    if ! reload_nginx; then
        echo "nginx reload failed; restoring $service in the upstream" >&2
        set_upstream "$service" up
        reload_nginx || true
        return 1
    fi
    # Give nginx time to hand over to the new workers before looking for
    # workers in graceful shutdown.
    sleep "$NGINX_HANDOVER_SECONDS"
    if ! wait_nginx_drained "$service"; then
        echo "restoring $service in the upstream" >&2
        set_upstream "$service" up
        reload_nginx || true
        return 1
    fi
}

roll() {
    local service=$1

    drain "$service"

    echo "==> recreating $service"
    compose stop -t 45 "$service"
    compose up -d --no-deps --force-recreate "$service"
    wait_healthy "$service"

    echo "==> putting $service back into rotation"
    set_upstream "$service" up
    reload_nginx
}

if ! compose ps --status running -q postgres | grep -q .; then
    echo "postgres is not running; start the stack first" >&2
    exit 1
fi
if ! compose ps --status running -q nginx | grep -q .; then
    echo "nginx is not running; start the stack first" >&2
    exit 1
fi

echo "==> applying database migrations"
compose run --rm --no-deps admin-init

roll sauron-1
roll sauron-2

echo "==> update complete"
