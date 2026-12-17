# macOS 標準の GNU Make 3.81 と Windows の Git Bash 向け。
.DEFAULT_GOAL := help

CARGO_FLAGS ?= --locked
MISE_CANDIDATES ?= $(HOME)/.local/bin/mise /opt/homebrew/bin/mise /usr/local/bin/mise
NO_MISE_TARGETS := help uninstall verify-sign

# GUI から make を呼ぶ場合も mise.toml のバージョンを使う。
ifneq ($(SYSTEM_TOOLS),1)
MISE ?= $(firstword $(shell command -v mise 2>/dev/null) $(wildcard $(MISE_CANDIDATES)))
ifeq ($(strip $(MISE)),)
ifneq ($(filter-out $(NO_MISE_TARGETS),$(MAKECMDGOALS)),)
$(error mise が見つかりません。MISE=/path/to/mise または SYSTEM_TOOLS=1 を指定してください)
endif
else
RUN := MISE_ACTIVATE_AGGRESSIVE=1 "$(MISE)" exec --
endif
endif

ifeq ($(OS),Windows_NT)
INSTALL_DIR ?= $(LOCALAPPDATA)/Programs/Skills Sync
APP_TASK := powershell.exe -NoProfile -NonInteractive -File packaging/local-windows.ps1
else
# ユーザー別にインストール済みの場合はログイン項目が指す場所を維持する。
INSTALL_DIR ?= $(shell if test -d "$$HOME/Applications/Skills Sync.app"; then printf '%s' "$$HOME/Applications"; else printf '%s' /Applications; fi)
APP_TASK := bash packaging/local-macos.sh
endif

.PHONY: help setup build release bundle dev fmt fmt-check lint check test ci test-install install uninstall run clean

help: ## 開発タスクの一覧を表示する
	@echo "Skills Sync   make <target>"
	@awk -F ':.*## ' '/^[a-zA-Z0-9_-]+:.*## / {printf "  %-14s%s\n", $$1, $$2}' Makefile
	@echo ""
	@echo "初回は make setup。PATH 上のツールを使う場合は SYSTEM_TOOLS=1"
	@echo "インストール先は INSTALL_DIR で変更できます（現在 $(INSTALL_DIR)）"

setup: ## mise のツールと Cargo の依存を取得する
ifneq ($(RUN),)
	"$(MISE)" install
endif
	$(RUN) cargo fetch $(CARGO_FLAGS)

build: ## デバッグ版をビルドする
	$(RUN) cargo build $(CARGO_FLAGS)

release: ## リリース版をビルドする
	$(RUN) cargo build --release $(CARGO_FLAGS)

bundle: release ## macOS の .app を作成する。Windows では .exe の場所を表示する
	$(RUN) $(APP_TASK) bundle "$(INSTALL_DIR)" release

dev: build ## デバッグ版に入れ替えて起動する
	$(RUN) $(APP_TASK) bundle "$(INSTALL_DIR)" debug
	$(RUN) $(APP_TASK) install "$(INSTALL_DIR)" debug

fmt: ## Rust コードを整形する
	$(RUN) cargo fmt --all

fmt-check: ## 書き換えずに整形を確認する
	$(RUN) cargo fmt --all --check

lint: ## 全ターゲットで Clippy の警告をエラーとして扱う
	$(RUN) cargo clippy $(CARGO_FLAGS) --all-targets --all-features -- -D warnings

check: fmt-check lint ## 整形と静的解析を確認する

test: ## テストを実行する
	$(RUN) cargo test $(CARGO_FLAGS)

ci: check test ## CI と同じ整形・静的解析・テストを実行する

test-install: build ## 一時フォルダで新規インストール・更新・削除を検証する
	$(RUN) $(APP_TASK) test-install "$(INSTALL_DIR)" debug

install: bundle ## 起動中のアプリを終了し、リリース版をインストールして起動する
	$(RUN) $(APP_TASK) install "$(INSTALL_DIR)" release

uninstall: ## 同期フォルダ・設定・履歴を残してアプリを取り除く
	$(APP_TASK) uninstall "$(INSTALL_DIR)"

run: install ## install と同じ手順でリリース版を起動する

ifneq ($(OS),Windows_NT)
.PHONY: verify-sign
verify-sign: ## インストール済みの macOS アプリの署名を検証する
	$(APP_TASK) verify-sign "$(INSTALL_DIR)"
endif

clean: ## Cargo のビルド成果物を削除する
	$(RUN) cargo clean
