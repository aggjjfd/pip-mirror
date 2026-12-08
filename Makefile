CARGO ?= cargo
TARGET ?= x86_64-unknown-linux-musl

.PHONY: release

release:
	CARGO_BUILD_JOBS=$${CARGO_BUILD_JOBS:-2} $(CARGO) build --release --target $(TARGET)
	python3 scripts/release_systemd.py --target $(TARGET)
