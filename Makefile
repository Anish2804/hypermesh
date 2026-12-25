# HyperMesh developer entrypoints. `make help` lists targets.
# Heavy targets run scripts/preflight.sh first (shared 8 GB dev laptop; see docs/ENVIRONMENT.md).

SHELL := /usr/bin/env bash
.SHELLFLAGS := -euo pipefail -c
.DEFAULT_GOAL := help

COMPOSE      := docker compose
PREFLIGHT    := ./scripts/preflight.sh
export CARGO_BUILD_JOBS ?= 2
FOUNDRY_PROFILE ?= local
SOLANA_RPC_PORT ?= 18899
SOLANA_LEDGER   ?= .local/solana-ledger

.PHONY: help
help: ## Show this help
	@grep -hE '^[a-zA-Z0-9_.-]+:.*?## ' $(MAKEFILE_LIST) | awk 'BEGIN{FS=":.*?## "}{printf "  \033[36m%-16s\033[0m %s\n",$$1,$$2}'

# ---------------------------------------------------------------- stack
.PHONY: up up-data up-pipeline up-sui up-full down ps logs smoke svm-up svm-down
up: ## Start the LITE stack (timescaledb, redis, anvil) and wait until healthy
	@$(PREFLIGHT) "make up"
	$(COMPOSE) --profile lite up -d --wait
	@./scripts/smoke.sh lite

up-data: ## Add Kafka (KRaft) and the schema registry to the running stack
	@$(PREFLIGHT) "make up-data"
	$(COMPOSE) --profile data up -d --wait
	@./scripts/smoke.sh data

up-pipeline: ## Start only what the data pipeline needs (timescaledb, redis, kafka, schema registry)
	@$(PREFLIGHT) "make up-pipeline"
	$(COMPOSE) up -d --wait timescaledb redis kafka schema-registry

up-sui: ## Add a Sui localnet (with faucet)
	@$(PREFLIGHT) "make up-sui"
	$(COMPOSE) --profile sui up -d
	@echo "sui localnet starting on 127.0.0.1:19000 (genesis takes ~30-60 s); check with: ./scripts/smoke.sh sui"

up-full: ## Everything in compose (benchmark/CI machines; too heavy for the 8 GB laptop)
	HM_MIN_MEM_MB=4096 $(PREFLIGHT) "make up-full"
	$(COMPOSE) --profile full up -d --wait

down: ## Stop and remove this project's containers (volumes kept)
	$(COMPOSE) --profile full down

ps: ## Show this project's containers
	$(COMPOSE) --profile full ps

logs: ## Tail logs of this project's containers
	$(COMPOSE) --profile full logs -f --tail=100

smoke: ## Verify the lite stack answers real requests
	@./scripts/smoke.sh lite

svm-up: ## Start solana-test-validator natively on port 18899 (ledger in .local/)
	@$(PREFLIGHT) "make svm-up"
	@mkdir -p $(SOLANA_LEDGER)
	nohup solana-test-validator --quiet --reset --ledger $(SOLANA_LEDGER) \
	  --rpc-port $(SOLANA_RPC_PORT) --faucet-port 18990 --gossip-port 18001 \
	  --dynamic-port-range 18002-18030 > .local/solana-validator.log 2>&1 & echo $$! > .local/solana-validator.pid
	@echo "solana-test-validator pid $$(cat .local/solana-validator.pid); check with: ./scripts/smoke.sh svm"

svm-down: ## Stop the solana-test-validator started by svm-up (only that pid)
	@if [ -f .local/solana-validator.pid ]; then kill $$(cat .local/solana-validator.pid) && rm .local/solana-validator.pid; fi

# ---------------------------------------------------------------- quality
.PHONY: fmt lint test test-evm test-rust test-solana build-solana test-cpp test-python test-web test-sui
fmt: ## Format all code
	forge fmt --root contracts/evm
	cargo fmt --all
	cd contracts/solana && cargo fmt --all
	cd ml && uv run ruff format .
	cd apps/web && pnpm exec prettier --write . --log-level warn

lint: ## Lint all code (same checks as CI fast path)
	forge fmt --root contracts/evm --check
	cargo fmt --all -- --check
	cargo clippy --workspace --all-targets -- -D warnings
	cd contracts/solana && cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings
	cd ml && uv run ruff check . && uv run ruff format --check . && uv run mypy
	cd apps/web && pnpm lint && pnpm typecheck

test: test-evm test-rust test-solana test-cpp test-python test-sui test-web ## Run all unit tests (sequentially, local depth)

test-evm: ## Foundry tests (FOUNDRY_PROFILE=local: short fuzz; CI uses profile ci)
	@$(PREFLIGHT) "forge test"
	cd contracts/evm && FOUNDRY_PROFILE=$(FOUNDRY_PROFILE) forge test

test-rust: ## Rust workspace tests
	@$(PREFLIGHT) "cargo test"
	cargo test --workspace

build-solana: ## Build the SBF programs (3 Anchor + 1 Pinocchio) into contracts/solana/target/deploy
	@$(PREFLIGHT) "cargo build-sbf"
	cd contracts/solana && for m in programs/solver_registry programs/intent_escrow programs/intent_filler pinocchio/intent_escrow_pinocchio; do \
	  cargo build-sbf --arch v3 --manifest-path $$m/Cargo.toml --sbf-out-dir target/deploy || exit 1; done

test-solana: build-solana ## Solana LiteSVM tests (64 stateful-fuzz cases locally; CI 256/1,000)
	@$(PREFLIGHT) "cargo test (solana)"
	cd contracts/solana && cargo test -p hm-solana-tests

backtest: ## Backtest on 21 days of real data with every cross-check (BACKTEST; ~2 min)
	./scripts/backtest.sh

paper: ## Paper trading on live data for 5 minutes, simulated fills only (PAPER)
	cargo build --release -p hm-paper
	./target/release/hm-paper live --minutes 5

test-cpp: ## C++ backtester tests
	@$(PREFLIGHT) "cmake build"
	cmake -S cpp -B cpp/build -G Ninja -DCMAKE_BUILD_TYPE=Debug
	cmake --build cpp/build -j 2
	ctest --test-dir cpp/build --output-on-failure

test-python: ## ML / serving tests
	cd ml && uv run pytest -q

test-sui: ## Sui Move tests in parallel groups (SUI_SEEDS=n fuzz seeds per property)
	@$(PREFLIGHT) "sui move test"
	./scripts/test-sui.sh $(or $(SUI_SEEDS),10)

test-web: ## Web unit tests
	cd apps/web && pnpm test

# ---------------------------------------------------------------- metrics
DEST ?= solana
.PHONY: scorecard secrets bench e2e pipeline searcher paper chaos train backtest deploy
scorecard: ## Regenerate the README "By the numbers" table from docs/SCORECARD.md
	python3 scripts/scorecard.py

secrets: ## Scan the working tree and history for secrets
	gitleaks git --redact --no-banner .
	gitleaks dir --redact --no-banner .

bench: ## Run benchmarks (suites are added per phase; see docs/BENCHMARK_PLAN.md)
	@./benchmarks/run.sh

e2e: ## Cross-chain E2E on local chains, DEST=solana (default) or sui
	cargo build -p hm-e2e
	forge build --root contracts/evm
	@if [ "$(DEST)" = sui ]; then cd contracts/sui && sui move build; fi
	./scripts/e2e.sh $(DEST)

searcher: up-pipeline ## Searcher on recorded mainnet state with reorgs, audited against the chain (SIMULATED)
	cargo build $(if $(filter release,$(HM_PROFILE)),--release) -p hm-indexer -p hm-consumers -p hm-searcher
	forge build --root contracts/evm
	./scripts/searcher.sh

pipeline: up-pipeline ## Pipeline run with reorgs and crashes, audited against a local chain (HM_PROFILE=release for load)
	cargo build $(if $(filter release,$(HM_PROFILE)),--release) -p hm-indexer -p hm-consumers -p hm-pipeline-e2e
	forge build --root contracts/evm
	./scripts/pipeline.sh

chaos train deploy: ## Implemented in later phases (see docs/PLAN.md)
	@echo "'make $@' is not implemented yet: it arrives in the phase listed in docs/PLAN.md." >&2; exit 2

.PHONY: clean
clean: ## Remove build artifacts only (never volumes or data)
	rm -rf target contracts/evm/out contracts/evm/cache cpp/build apps/web/.next
