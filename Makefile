WASM := target/wasm32v1-none/release/smol.wasm

default: build

all: check

# `stellar contract build` (stellar-cli 30+) already optimizes the Wasm in place.
build:
	stellar contract build
	@ls -l $(WASM)
	@sha256sum $(WASM)

# The populated v1 -> current upgrade test loads $(WASM), so build first.
test: build
	cargo test --locked

lint:
	cargo fmt --check
	cargo clippy --all-targets -- -D warnings

verify-ext:
	./scripts/verify-ext-wasm.sh

# Every live v1 spec entry must be byte-identical; additive entries are allowed.
spec-parity: build
	./scripts/check-spec-parity.py --superset $(WASM) ext/smol_v1.wasm

check: lint verify-ext test spec-parity

fmt:
	cargo fmt --all

clean:
	cargo clean

.PHONY: default all build test lint verify-ext spec-parity check fmt clean
