# QuietDB tasks. Toolchain versions are pinned in mise.toml.
SHELL := /bin/bash
RUN := mise exec --
APP := target/release/bundle/macos/QuietDB.app

.PHONY: setup dev dev-browser app install test test-db lint fmt db-up db-seed db-down clean

## Install the toolchain (Rust, Node) and JavaScript dependencies.
setup:
	mise install
	$(RUN) npm ci

## Run the desktop app with hot reload.
dev:
	$(RUN) npx tauri dev

## Run the UI in a browser against the dev bridge (http://localhost:1420).
dev-browser:
	$(RUN) cargo build -p quietdb-bridge
	trap 'kill 0' EXIT; ./target/debug/quietdb-bridge 1421 & $(RUN) npx vite

## Build the release QuietDB.app bundle.
app:
	$(RUN) npx tauri build --bundles app
	@du -sh $(APP)

## Copy the release bundle to ~/Applications (replacing an older copy).
install: app
	mkdir -p ~/Applications/QuietDB.app
	rsync -a --delete $(APP)/ ~/Applications/QuietDB.app/
	@echo "Installed ~/Applications/QuietDB.app"

## Unit tests (Rust + TypeScript) and type checks; no databases needed.
test:
	$(RUN) cargo test --workspace
	$(RUN) npx vitest run
	$(RUN) npx svelte-check --tsconfig ./tsconfig.json --fail-on-warnings

## Integration tests against throwaway PostgreSQL, MySQL and CockroachDB containers.
test-db:
	./scripts/dev-dbs.sh up
	trap './scripts/dev-dbs.sh down' EXIT; eval "$$(./scripts/dev-dbs.sh env)" && $(RUN) cargo test -p quietdb-core --test engines

## Formatting and lints.
lint:
	$(RUN) cargo fmt --all --check
	$(RUN) cargo clippy --workspace --all-targets -- -D warnings
	$(RUN) npx svelte-check --tsconfig ./tsconfig.json --fail-on-warnings

fmt:
	$(RUN) cargo fmt --all

## Local databases with sample data for trying the app.
db-up:
	./scripts/dev-dbs.sh up

db-seed:
	./scripts/dev-dbs.sh seed

db-down:
	./scripts/dev-dbs.sh down

## Remove build outputs and installed JavaScript dependencies (inside the repo only).
clean:
	rm -rf ./dist ./node_modules ./target ./src-tauri/gen
