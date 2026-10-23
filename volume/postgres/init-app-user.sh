# NOTE: no shebang line on purpose — the postgres entrypoint either sources
# .sh init files or execs them; without a shebang the exec path falls back to
# bash interpreting the file, which avoids bind-mount exec quirks (Docker
# Desktop on macOS: "bad interpreter: Permission denied").
set -euo pipefail

# Creates the low-privilege application user on first init. The image
# superuser is always "postgres" (its password comes from POSTGRES_ADMIN_PASSWORD
# or BIFROST_DB_ADMIN_PASSWORD); the app user gets the app database as owner
# only — no superuser, createdb or createrole.

: "${POSTGRES_APP_USER:?POSTGRES_APP_USER is required}"
: "${POSTGRES_APP_PASSWORD:?POSTGRES_APP_PASSWORD is required}"
: "${POSTGRES_DB:?POSTGRES_DB is required}"

psql -v ON_ERROR_STOP=1 --username postgres --dbname postgres <<-EOSQL
CREATE USER "${POSTGRES_APP_USER}" WITH PASSWORD '${POSTGRES_APP_PASSWORD}';
ALTER DATABASE "${POSTGRES_DB}" OWNER TO "${POSTGRES_APP_USER}";
EOSQL
