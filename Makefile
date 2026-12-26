.PHONY: dirs dev down reset logs test e2e e2e-live test-live lint fmt api web-build image testserver clean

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
	$(WEB) sh -c '$(NPM_DEPS) && npm run typecheck && npm test'

# The production image in a real browser, against stand-ins for the hosters (see e2e/). Its own
# containers and volumes, no ports: a running dev stack is not touched. ARGS go to Playwright,
# e.g. ARGS="organize" or ARGS="-g duplicate". Traces of failed tests: e2e/results/traces.
E2E := docker compose -f e2e/compose.yml
e2e:
	@rm -rf e2e/results && mkdir -p e2e/results
	$(E2E) down -v --remove-orphans
	$(E2E) --profile build build
	$(E2E) run --rm tests npx playwright test $(ARGS); status=$$?; \
		$(E2E) down -v; exit $$status

# holsdir in a browser against the real DDownload, with the account in .env.test and the links (the
# parts of one archive) in links.txt. Uses real traffic: it prints how much.
LIVE := docker compose -p holsdir-e2e-live -f e2e/compose.yml
e2e-live:
	@mkdir -p e2e/results
	$(LIVE) --profile build --profile live build runtime holsdir live
	$(LIVE) run --rm live npx playwright test -c live.config.ts $(ARGS); status=$$?; \
		$(LIVE) --profile live down -v; exit $$status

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

build_push:
	docker build -t ghcr.io/cars10/holsdir:latest .
	docker push ghcr.io/cars10/holsdir:latest

testserver:
	docker compose exec api cargo run -p holsdir --example testserver -- $(ARGS)

# Removes containers and the cargo, target and node_modules volumes.
clean:
	docker compose down -v --remove-orphans
