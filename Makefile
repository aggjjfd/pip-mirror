CARGO ?= cargo
TARGET ?= x86_64-unknown-linux-musl
# 交付目录输出位置；默认放在仓库内 dist/，空间不足时指向其他盘
OUTPUT ?= dist

.PHONY: release incremental-bundle

release:
	CARGO_BUILD_JOBS=$${CARGO_BUILD_JOBS:-2} $(CARGO) build --release --target $(TARGET)
	python3 scripts/release_systemd.py --target $(TARGET) --output $(OUTPUT)

incremental-bundle:
	CARGO_BUILD_JOBS=$${CARGO_BUILD_JOBS:-2} $(CARGO) build --release --target $(TARGET)
	python3 scripts/package_incremental.py --target $(TARGET) --output $(OUTPUT)
