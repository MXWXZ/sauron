# NOTE: no shebang line on purpose — the postgres entrypoint sources or execs
# .sh init files; without a shebang the exec path falls back to bash, which
# avoids bind-mount exec quirks (Docker Desktop on macOS).
set -euo pipefail

# Creates the low-privilege application user on first init. The image
# superuser is always "postgres"; the app user owns the app database only.
: "${POSTGRES_APP_USER:?POSTGRES_APP_USER is required}"
: "${POSTGRES_APP_PASSWORD:?POSTGRES_APP_PASSWORD is required}"
: "${POSTGRES_DB:?POSTGRES_DB is required}"

psql -v ON_ERROR_STOP=1 --username postgres --dbname postgres <<-EOSQL
CREATE USER "${POSTGRES_APP_USER}" WITH PASSWORD '${POSTGRES_APP_PASSWORD}';
ALTER DATABASE "${POSTGRES_DB}" OWNER TO "${POSTGRES_APP_USER}";
EOSQL
