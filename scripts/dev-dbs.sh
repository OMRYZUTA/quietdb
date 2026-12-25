#!/usr/bin/env bash
# Throwaway local databases for development and integration tests.
#
#   scripts/dev-dbs.sh up      start PostgreSQL, MySQL and CockroachDB containers
#   scripts/dev-dbs.sh seed    load the sample "shop" data into all three
#   scripts/dev-dbs.sh down    stop and remove the containers
#   scripts/dev-dbs.sh env     print the QUIETDB_TEST_* variables for the tests
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PG_PORT=55432
MYSQL_PORT=53306
CRDB_PORT=56257
PASSWORD=secret

wait_for() {
  local name=$1
  shift
  for _ in $(seq 1 90); do
    if "$@" >/dev/null 2>&1; then
      return 0
    fi
    sleep 1
  done
  echo "$name did not become ready" >&2
  return 1
}

up() {
  docker run -d --rm --name quietdb-pg -l quietdb-dev -e POSTGRES_PASSWORD=$PASSWORD -e POSTGRES_DB=app \
    -p $PG_PORT:5432 postgres:17-alpine >/dev/null
  docker run -d --rm --name quietdb-mysql -l quietdb-dev -e MYSQL_ROOT_PASSWORD=$PASSWORD -e MYSQL_DATABASE=app \
    -p $MYSQL_PORT:3306 mysql:8.4 >/dev/null
  docker run -d --rm --name quietdb-crdb -l quietdb-dev -p $CRDB_PORT:26257 \
    cockroachdb/cockroach:latest start-single-node --insecure >/dev/null
  wait_for PostgreSQL docker exec quietdb-pg pg_isready -U postgres -d app
  wait_for MySQL docker exec quietdb-mysql mysql -uroot -p$PASSWORD -e "select 1"
  wait_for CockroachDB docker exec quietdb-crdb ./cockroach sql --insecure -e "CREATE DATABASE IF NOT EXISTS app"
  echo "PostgreSQL :$PG_PORT  MySQL :$MYSQL_PORT  CockroachDB :$CRDB_PORT (users postgres/root, password $PASSWORD)"
}

seed() {
  docker exec -i quietdb-pg psql -q -v ON_ERROR_STOP=1 -U postgres -d app <"$ROOT/dev/seed/postgres.sql"
  docker exec -i quietdb-mysql mysql -uroot -p$PASSWORD <"$ROOT/dev/seed/mysql.sql" 2>&1 | grep -v "Using a password" || true
  docker exec -i quietdb-crdb ./cockroach sql --insecure -d app <"$ROOT/dev/seed/postgres.sql" >/dev/null
  echo "seeded schema 'shop' in all three databases"
}

down() {
  docker stop quietdb-pg quietdb-mysql quietdb-crdb >/dev/null 2>&1 || true
}

env_vars() {
  echo "export QUIETDB_TEST_PG=127.0.0.1:$PG_PORT:postgres:$PASSWORD:app"
  echo "export QUIETDB_TEST_MYSQL=127.0.0.1:$MYSQL_PORT:root:$PASSWORD:app"
  echo "export QUIETDB_TEST_CRDB=127.0.0.1:$CRDB_PORT:root::app"
}

case "${1:-}" in
  up) up ;;
  seed) seed ;;
  down) down ;;
  env) env_vars ;;
  *)
    echo "usage: $0 up|seed|down|env" >&2
    exit 2
    ;;
esac
