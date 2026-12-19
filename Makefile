.PHONY: fmt clippy test check build

fmt:
	cargo fmt --all -- --check

clippy:
	cargo clippy --all-targets -- -D warnings

test:
	cargo test --locked

check: fmt clippy test

build:
	cargo build --locked
