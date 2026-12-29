.PHONY: build install check test live

build:
	cargo build --release --locked

install:
	cargo install --locked --path .

check:
	cargo fmt --check
	cargo clippy --all-targets --all-features -- -D warnings

test:
	cargo test --locked $(TEST_ARGS)

live:
	cargo test --locked --lib -- --ignored
	cargo test --locked --test live -- --ignored
