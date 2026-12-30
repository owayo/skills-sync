# 開発と検証

- ツールチェーンと依存は `make setup` で用意し、`make ci` で整形・Clippy・テストを確認する。
- Rust や Windows 用 NSIS の版を変えたら、`mise lock -p windows-x64 -p macos-arm64 -p linux-x64` で `mise.lock` を更新する。NSIS の ZIP の URL と SHA-256 を配布元と照合する。
- ビルドやテストの手順を変えたら、[英語](docs/development.md)と[日本語](docs/development.ja.md)の開発ガイドを更新する。
- 同期の手動検証では `SKILLS_SYNC_HOME` に一時フォルダの絶対パスを指定する。インストールと更新は `make test-install` で検証する。
- フォルダの初期選択を変更したときは、設定を保存する前と読み戻した後を確認し、英語・日本語の README を更新する。
- リリースの作成と配布ファイルの確認は [パッケージ作成手順](packaging/README.md) に従う。
- CI と Release は、各 OS のビルドとインストーラー検証を同じジョブで実行する。配布ファイル名を変えたら、両ワークフローと英日 README の記載を照合する。
- 設計判断は `docs/adr/NNNN-題名.md` に 1 件ずつ記録し、[一覧](docs/adr/README.md)に番号、題名、状態、本文へのリンクを追加する。方針を変更したときは以前の記録も残し、新旧の文書を相互にリンクして状態を更新する。
