# 開発

[README に戻る](../README.ja.md) · [English](development.md) · [設計判断の一覧](adr/README.md) · [脆弱性の報告](../SECURITY.md#脆弱性の報告)

Skills Sync は Rust と GPUI で作られています。

macOS では Xcode Command Line Tools を用意します。Windows では Visual Studio Build Tools の C++ デスクトップ開発環境、Git Bash、GNU Make が必要です。リポジトリを取得し、以降のコマンドはリポジトリ直下で実行します。

```bash
git clone https://github.com/owayo/skills-sync.git
cd skills-sync
```

Windows では Git Bash で Make を実行してください。PowerShell 7 から Git Bash を開くと、検索パスの違いで `Get-FileHash` が見つからないことがあります。インストールや MSIX 作成時には Windows PowerShell 既定のモジュール検索パスを使います。

<!-- standard:dev:start -->
[mise](https://mise.jdx.dev/) が必要です。ツールの版は `mise.toml` で固定しています。

```bash
make setup   # ツールチェーン (mise) と依存を取得する
make ci      # CI と同じ検査 (書き換えない)
```

| コマンド | 説明 |
|---|---|
| `make setup` | ツールチェーン (mise) と依存を取得する |
| `make build` | デバッグ版をビルドする |
| `make release` | リリース版をビルドする |
| `make bundle` | リリース版をアプリにまとめる |
| `make dev` | デバッグ版のアプリを起動する |
| `make run` | リリース版のアプリをインストールして起動する |
| `make test` | テストを実行する |
| `make lint` | clippy を警告ゼロで通す |
| `make fmt` | コードを整形する (書き換える) |
| `make fmt-check` | 整形済みかを確かめる (書き換えない) |
| `make check` | 整形と静的検査 (書き換えない) |
| `make ci` | CI と同じ検査 (書き換えない) |
| `make install` | リリース版のアプリを INSTALL_DIR に入れる |
| `make uninstall` | INSTALL_DIR からアプリを取り除く |
| `make clean` | ビルド成果物を消す |

`make` でターゲットの一覧を表示します。リリースは GitHub Actions で行います (**Actions → Release → Run workflow**)。
<!-- standard:dev:end -->

## ローカルでのインストールとテスト

相手の PC を待たせる時間を短くするため、デバッグ版とテストでもファイル検証に使う BLAKE3 を最適化します。`mise exec -- cargo test --locked stream_large_file -- --ignored` で、一時フォルダを使った同一 PC 内の 240 MiB の転送を確認できます。このベンチマークは `make ci` の対象外です。

`make test-install` で、一時フォルダでのインストール、更新、削除を検証できます。PATH 上の Rust を使う場合は `make SYSTEM_TOOLS=1 build` を実行します。

`make install`、`make run`、`make dev` は、新しいビルドの準備ができてから、インストール先で実行中のアプリに終了を要求します。終了を確認したらアプリを入れ替えます。初回も更新時も、インストール後に新しいアプリが起動します。

macOS の既定のインストール先は `/Applications` です。`~/Applications` のアプリが起動中なら、インストール前に終了してください。元のアプリはそのまま残ります。自動起動を引き継ぐには、新しいアプリの設定で「[PC 起動時に開始](configuration.ja.md#pc-起動時に開始)」をいったんオフにしてからオンに戻します。

管理者がインストールしたアプリを更新するときは、インストール先のフォルダに書き込み権限が必要です。旧版のアプリ自体に書き込めない場合、旧版は同じフォルダに `.skills-sync.XXXXXXXX.app` という隠しファイルとして残ります。実際の保存先は更新時にターミナルに表示されます。

ローカル署名には、利用できる場合は既存の証明書を再利用します。`CODESIGN_IDENTITY` で証明書を指定でき、`make verify-sign` で署名を確認できます。

Windows のインストール先は `%LOCALAPPDATA%\Programs\Skills Sync` です。配布版がすでにある場合は別のフォルダを選びます。どちらの OS でも `make install INSTALL_DIR="$HOME/Applications"` のように保存先を指定できます。削除時も同じ `INSTALL_DIR` を指定してください。

## ソースからビルド

インストールせずにビルドする場合は、[mise.toml](../mise.toml) に指定した Rust を使います。次のコマンドは `target` に出力します。

```bash
mise exec -- cargo build --release --locked --target-dir target
```

Windows では `target\release\skills-sync.exe` を起動します。macOS では次のコマンドで実行ファイルと同じディレクトリに `Skills Sync.app` を作成します。Cargo の出力先を変える場合は、実際のパスを渡してください。

```bash
sh packaging/bundle-macos.sh target/release/skills-sync
```

GitHub Actions の「CI」を手動実行しても、公開せずに両 OS のアプリとインストーラーを取得できます。[ビルドと配布の手順](../packaging/README.md)に検証方法をまとめています。

`docs/**`、`README.md`、`README.*.md` だけを変更した場合、push やプルリクエストで CI は起動しません。手動では実行できます。

Ubuntu で `Cargo.toml` から版を取得すると、macOS と Windows のジョブがそれぞれ動き始めます。各ジョブでリリース版をビルド、テストし、アーカイブからインストーラーを作って検証します。OS ごとに検証を終えた時点で成果物を取得できます。詳しくは [ADR 0001](adr/0001-native-ci.md#日本語) をご覧ください。

- macOS ではビルド前に `make setup`、`make ci`、`make test-install` を実行します。
- Windows ではテスト用 MSIX とローカル更新も確認します。

## Homebrew の Cask

[Release](../.github/workflows/release.yml) は公開したファイルの検証後、Microsoft Store への提出とは独立して [Cask の更新処理](../.github/actions/homebrew/action.yml)を実行します。[手動更新](../.github/workflows/homebrew.yml)でも同じ処理を使います。Apple Silicon 用アーカイブの SHA-256 が公開値と一致したら [Cask](https://github.com/owayo/homebrew-skills-sync/blob/main/Casks/skills-sync.rb) を更新します。`dry_run` では更新しません。

`make test-homebrew` で更新処理をオフラインでテストできます。`make ci` とリリース前の検査でも実行します。最新の正式版と再同期するには `gh workflow run homebrew.yml --ref main` を実行します。版とハッシュが一致すればコミットは作りません。Cask の方が新しい場合や同じ版のハッシュが変わった場合は停止します。

## Microsoft Store 用の MSIX

Windows x64 と Windows SDK が必要です。Git Bash で `make store-check` を実行すると、テスト用の製品情報で MSIX を作って展開し、実行ファイル、版、アイコン、ライセンス、自動起動の設定を検査してから削除します。アプリや証明書はインストールしません。`make ci` に含まれる `make test-store-submit` は、mise で固定した Python とローカルの模擬サーバーを使います。認証情報は不要です。

Windows x64 では [Cargo の設定](../.cargo/config.toml)で C ランタイムを実行ファイルに組み込みます。MSIX の作成時に `dumpbin` で Visual C++ ランタイム DLL への依存が見つかった場合は、環境変数 `RUSTFLAGS` が設定を上書きしていないか確認してください。

提出用の MSIX を手元で作るときは、[製品 ID](https://partner.microsoft.com/ja-JP/dashboard/products/9PGDCPHHJK89/identity) のパッケージ名と発行元の情報を[パッケージ作成手順の表](../packaging/README.md#github-の設定)に従って環境変数に設定します。`make store` を実行すると、`dist/store/` に署名前の MSIX ができます。

GitHub Actions の **Release** では、各 OS の `Package` ジョブがビルドからインストーラーの検証までを同じランナーで実行します。`dry_run` をオンにすると、テスト用 MSIX と両 OS の配布物を検証し、SHA-256 の一覧を出力します。`store` は既定でオンですが、試行時は提出しません。初回は `store` をオフにして本番実行し、成果物 `store-msix` を使って Partner Center から提出します。初回公開後は `main` で `store` をオンにすると、GitHub Release の検証後に MSIX と[日英の掲載文](../packaging/store/listings.toml)を審査に提出します。詳しくは[提出と再実行の手順](../packaging/README.md#microsoft-store-に提出する)をご覧ください。

## テスト

`SKILLS_SYNC_HOME` にテスト専用のホームの絶対パスを指定すると、同期先と設定の保存場所を実環境から分離できます。この間は OS のログイン設定を変更しません。テストは一時フォルダとループバック接続を使います。

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo test --release --locked stream_large_file -- --ignored
cargo test --release --locked benchmark_body_search -- --ignored --nocapture
cargo test --release --locked benchmark_unmanaged_folders -- --ignored --nocapture
```

フォルダのベンチマークでは、スキル 1 件と管理外のフォルダ 0 個または 128 個をスキャンします。ディスク上のファイル数は同じまま、前回のファイル記録が 0 件の場合と 8,192 件の場合を比較できます。各条件で 1 回の予備実行後、7 回の所要時間をマイクロ秒で表示します。
