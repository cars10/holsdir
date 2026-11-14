.PHONY: dev down reset logs run web web-build test lint fmt api build image clean

# Full dev stack in Docker: backend on :8080 (auto-rebuild), UI on :5173 (hot reload).
dev:
	docker compose up --build

down:
	docker compose down

# Fresh start: stops the stack and deletes the dev database and downloads.
reset:
	docker compose down --remove-orphans
	docker run --rm -v "$(CURDIR):/w" alpine sh -c 'rm -rf /w/data /w/downloads'
	mkdir -p data downloads

logs:
	docker compose logs -f api

# Without Docker: run these two in separate terminals.
run:
	cargo run -p holsdir

web:
	cd web && npm run dev

web-build:
	cd web && npm ci && npm run build

test:
	cargo test --workspace
	cd web && npm run typecheck

lint:
	cargo fmt --all --check
	cargo clippy --workspace --all-targets -- -D warnings
	cd web && npm run typecheck

fmt:
	cargo fmt --all

# Regenerate the OpenAPI spec and the TypeScript client types from the Rust code.
api:
	cargo run -q -p holsdir -- openapi > web/openapi.json
	cd web && npm run api

# Release binary with the UI embedded.
build: web-build
	cargo build --release -p holsdir

image:
	docker build -t holsdir:dev .

clean:
	cargo clean
	rm -rf web/dist web/node_modules
