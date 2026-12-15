.PHONY: setup fmt-check lint test ci

setup: ## ビルドに必要なツールをインストール
	mise install

fmt-check: ## コードのフォーマットを確認
	mise exec -- cargo fmt --check

lint: ## 静的解析
	mise exec -- cargo clippy --locked --all-targets --all-features -- -D warnings

test: ## テストを実行
	mise exec -- cargo test --locked

ci: fmt-check lint test ## CI と同じチェックを実行
