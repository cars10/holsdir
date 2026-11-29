.PHONY: dirs dev down reset logs test test-live lint fmt api web-build image testserver clean

# Everything runs in the dev containers from compose.yml; the host only needs Docker and make.
# They run as your uid/gid so files written into the repo and the bind mounts stay yours.
export HOST_UID := $(shell id -u)
export HOST_GID := $(shell id -g)
API := docker compose run --rm --no-deps -T api
WEB := docker compose run --rm --no-deps -T web
# node_modules lives in a volume the dev server shares, so only reinstall when the lockfile changed.
NPM_DEPS := [ node_modules/.package-lock.json -nt package-lock.json ] || npm ci --no-audit --no-fund

# Bind-mounted folders: Docker would create missing ones as root, and the containers run as
# uid 1000, so create them as you first.
dirs:
	@mkdir -p data downloads media

# Full dev stack: backend on :8080 (auto-rebuild), UI on :5173 (hot reload).
dev: dirs
	docker compose up --build

down:
	docker compose down

# Fresh start: stops the stack and deletes the dev database and downloads.
reset:
	docker compose down --remove-orphans
	docker run --rm -v "$(CURDIR):/w" alpine sh -c 'rm -rf /w/data /w/downloads'
	mkdir -p data downloads media

logs:
	docker compose logs -f api

test: dirs
	$(API) cargo test --workspace
	$(WEB) sh -c '$(NPM_DEPS) && npm run typecheck'

# Live plugin tests against the real services; credentials in .env.test
# (see crates/holsdir-hosters/tests/live.rs).
test-live: dirs
	$(API) cargo test -p holsdir-hosters --test live -- --ignored

lint: dirs
	$(API) cargo fmt --all --check
	$(API) cargo clippy --workspace --all-targets -- -D warnings
	$(WEB) sh -c '$(NPM_DEPS) && npm run typecheck'

fmt: dirs
	$(API) cargo fmt --all

# Regenerate the OpenAPI spec and the TypeScript client types from the Rust code.
api: dirs
	$(API) cargo run -q -p holsdir -- openapi > web/openapi.json.tmp
	mv web/openapi.json.tmp web/openapi.json
	$(WEB) sh -c '$(NPM_DEPS) && npm run api'

web-build:
	$(WEB) sh -c '$(NPM_DEPS) && npm run build'

# Production image (release binary with the UI embedded).
image:
	docker build -t holsdir:dev .

# File server for engine testing inside the running dev stack (`make dev`); see
# crates/holsdir/examples/testserver.rs. Pass e.g. ARGS="verify /opt/downloads/big.bin 5368709120".
testserver:
	docker compose exec api cargo run -p holsdir --example testserver -- $(ARGS)

# Removes containers and the cargo, target and node_modules volumes.
clean:
	docker compose down -v --remove-orphans
