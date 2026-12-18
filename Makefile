# make check: fmt, clippy, tests and the 5,000-run simulation. make mutants: cargo-mutants on the core.
# make demo: rebuild the sealed HDFS demo's inputs from LogHub and replay it offline.
# make netdiag: replay the sealed network-diagnosis demo offline (its inputs ship with it).
.PHONY: check fmt clippy test mutants demo netdiag

check: fmt clippy test

fmt:
	cargo fmt --all -- --check

clippy:
	cargo clippy --workspace --all-targets

test:
	cargo test --workspace

# A shared CARGO_TARGET_DIR misreports kills, so mutants get their own; warnings-as-errors would hide survivors.
mutants:
	env -u CARGO_TARGET_DIR cargo mutants -p gavel-core --cap-lints=true --timeout 300

# Downloads HDFS_v1 (187 MB, sha256-checked) from Zenodo. ZIP=path/to/HDFS_v1.zip skips the download.
TARGET_DIR = $(shell cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
demo:
	cargo build --release -p gavel-cli
	python3 -I tools/fetch-hdfs-demo.py demo/hdfs $(if $(ZIP),--zip $(ZIP))
	PATH="$(TARGET_DIR)/release:$$PATH" sh demo/hdfs/rerun.sh

netdiag:
	cargo build --release -p gavel-cli
	PATH="$(TARGET_DIR)/release:$$PATH" sh demo/netdiag/rerun.sh
