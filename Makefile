# macOS の GNU Make 3.81 と Windows の Git Bash に対応する。
.DEFAULT_GOAL := help

CARGO_FLAGS ?= --locked
MISE_CANDIDATES ?= $(HOME)/.local/bin/mise /opt/homebrew/bin/mise /usr/local/bin/mise
NO_MISE_TARGETS := help uninstall verify-sign

# GUI から限られた PATH で make を起動した場合も固定した版のツールを使う。
ifneq ($(SYSTEM_TOOLS),1)
MISE ?= $(firstword $(shell command -v mise 2>/dev/null) $(wildcard $(MISE_CANDIDATES)))
ifeq ($(strip $(MISE)),)
ifneq ($(filter-out $(NO_MISE_TARGETS),$(MAKECMDGOALS)),)
$(error mise was not found. Set MISE=/path/to/mise or SYSTEM_TOOLS=1 to use tools on PATH)
endif
else
RUN := MISE_ACTIVATE_AGGRESSIVE=1 "$(MISE)" exec --
endif
endif

ifeq ($(OS),Windows_NT)
INSTALL_DIR ?= $(LOCALAPPDATA)/Programs/Skills Sync
# Let Windows PowerShell find its own modules when make inherits PowerShell 7's search path.
WINDOWS_POWERSHELL := env -u PSModulePath powershell.exe -NoProfile -NonInteractive -File
APP_TASK := $(WINDOWS_POWERSHELL) packaging/local-windows.ps1
HIDDEN_TARGETS := verify-sign
else
INSTALL_DIR ?= /Applications
APP_TASK := bash packaging/local-macos.sh
HIDDEN_TARGETS := store store-check
endif

.PHONY: help setup build release bundle dev fmt fmt-check lint check test ci test-install install uninstall run clean

help: ## Show this help
	@echo "Skills Sync   make <target>"
	@awk -F ':.*## ' -v hidden=" $(HIDDEN_TARGETS) " '/^[a-zA-Z0-9_-]+:.*?## / && !index(hidden, " " $$1 " ") {printf "  %-18s %s\n", $$1, $$2}' Makefile
	@echo ""
	@echo "Run make setup for the versions in mise.toml or set SYSTEM_TOOLS=1 to use tools on PATH."
	@echo "Set INSTALL_DIR to change the install location (currently $(INSTALL_DIR))."
	@echo "Publish a release from GitHub Actions > Release > Run workflow."

setup: ## Install the toolchain (mise) and dependencies
ifneq ($(RUN),)
	"$(MISE)" install
endif
	$(RUN) cargo fetch $(CARGO_FLAGS)

build: ## Build a debug binary
	$(RUN) cargo build $(CARGO_FLAGS)

release: ## Build a release binary
	$(RUN) cargo build --release $(CARGO_FLAGS)

bundle: release ## Package the release build as an app
	$(RUN) $(APP_TASK) bundle "$(INSTALL_DIR)" release

dev: build ## Launch the debug app
	$(RUN) $(APP_TASK) bundle "$(INSTALL_DIR)" debug
	$(RUN) $(APP_TASK) install "$(INSTALL_DIR)" debug

fmt: ## Format the code (rewrites files)
	$(RUN) cargo fmt --all

fmt-check: ## Check the formatting (no changes)
	$(RUN) cargo fmt --all -- --check

lint: ## Run clippy with warnings as errors
	$(RUN) cargo clippy $(CARGO_FLAGS) --all-targets -- -D warnings

check: fmt-check lint ## Run fmt-check and lint (no changes)

test: ## Run the tests
	$(RUN) cargo test $(CARGO_FLAGS)

.PHONY: test-store-submit
test-store-submit: ## Test Store submissions against a local server
	$(RUN) python -B packaging/store/test_submit.py

.PHONY: test-homebrew
test-homebrew: ## Test Homebrew cask updates without contacting GitHub
	$(RUN) python -B packaging/homebrew/test_update.py

ci: check test test-store-submit test-homebrew ## Run the same checks as CI (no changes)

ifeq ($(OS),Windows_NT)
.PHONY: store store-check
store: release ## Build the unsigned MSIX for Partner Center
	$(RUN) $(WINDOWS_POWERSHELL) packaging/store/package.ps1

store-check: release ## Build and verify a test MSIX
	$(RUN) $(WINDOWS_POWERSHELL) packaging/store/package.ps1 -TestOnly
endif

test-install: build ## Test install, update and removal in a temporary folder
	$(RUN) $(APP_TASK) test-install "$(INSTALL_DIR)" debug

install: bundle ## Install the release app to INSTALL_DIR
	$(RUN) $(APP_TASK) install "$(INSTALL_DIR)" release

uninstall: ## Remove the app from INSTALL_DIR
	$(APP_TASK) uninstall "$(INSTALL_DIR)"

run: install ## Install the release app and launch it

ifneq ($(OS),Windows_NT)
.PHONY: verify-sign
verify-sign: ## Verify the signature of the installed macOS app
	$(APP_TASK) verify-sign "$(INSTALL_DIR)"
endif

clean: ## Remove build artifacts
	$(RUN) cargo clean
