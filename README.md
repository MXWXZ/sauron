# sauron

## Production deployment

### Configure

Edit `.env.prod` and `conf.prod.yml`. Keep the Postgres/Redis credentials in
both files in sync, percent-encode URL-special characters in the DSNs
(`@` → `%40`), and make the config world-readable:

```sh
chmod 644 conf.prod.yml
```

### Start

```sh
docker build -t sauron:latest .   # add --platform linux/amd64 if the server differs
docker compose --env-file .env.prod -f docker-compose.prod.yml up -d
```

Open `http://<host>:8080`.

### Update

Build or pull the new image, keeping the tag in `SAURON_IMAGE`, then:

```sh
./update.sh
```

In-flight requests are given up to 3600s to finish; override with
`DRAIN_TIMEOUT_SECONDS=<seconds> ./update.sh`.

### Operations

```sh
# status / logs
docker compose --env-file .env.prod -f docker-compose.prod.yml ps
docker compose --env-file .env.prod -f docker-compose.prod.yml logs -f sauron-1

# rotate the admin password
docker compose --env-file .env.prod -f docker-compose.prod.yml \
  run --rm --no-deps sauron-1 admin init <username> <password> -f
```

- Config changes: edit `conf.prod.yml`, then run `./update.sh`.
- Data: PostgreSQL in `volume/postgres/data`, Redis in `volume/redis/data`.
- nginx serves plain HTTP on 8080; terminate TLS upstream.
- Do not run this stack and the development compose stack at the same time
  (same compose project name and `volume/postgres/data`).
