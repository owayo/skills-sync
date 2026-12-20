# インストーラーの作成

## 公開せずに試す

GitHub の **Actions → Desktop builds → Run workflow** でブランチを選びます。完了したら実行結果の Artifacts から `skills-sync-<version>-macos-arm64.pkg` または `skills-sync-<version>-windows-x64-setup.exe` をダウンロードします。アプリを直接展開して使うための CPU 別アーカイブも同じ場所にあります。

インストーラーとアーカイブのどちらにも [MIT ライセンス](../LICENSE)が入ります。検証時に原文と照合するファイルは次のとおりです。

- macOS では `Skills Sync.app/Contents/Resources/LICENSE`
- Windows では `skills-sync.exe` と同じフォルダの `LICENSE`

### macOS

macOS では Apple Silicon 用のアーカイブから実行ファイルを取り出します。Dock と Finder 用のアイコンは [512 px の PNG](../assets/app-icon.png) から生成し、署名前にアプリに組み込みます。アプリをアドホック署名した後、未署名のインストーラーを作ります。Apple の Developer ID による署名と公証は行いません。

パッケージを展開し、アプリと更新用ヘルパーがどちらも arm64 専用であること、アプリの署名とバージョンを確認します。アイコンの検査項目は、組み込み時のファイルとの一致と、各サイズの標準解像度と Retina 用の画像が揃っていることです。

macOS ランナーでは 2 回インストールします。初回は起動を選ぶと、ログイン中のユーザーとしてアプリが開きます。次は起動を選ばずに上書きします。コマンドラインからの標準インストールでは起動しません。

### Windows

x64 版の ZIP に入っている実行ファイルを NSIS でパッケージ化します。対話インストールでは完了画面で起動を選べます。サイレントインストールでは起動しません。

Windows ランナーでは新規インストール後にヘッドレス同期を起動し、上書き時に終了することを確認します。新規インストールと上書きの両方で、実行ファイルのハッシュを元のファイルと照合し、スタートメニューのショートカットとバージョンも確認します。

GPUI はタイトルバーのアイコンを実行ファイルのリソース ID 1 から読み込みます。上書き後にこの ID で 16 px と 32 px のアイコンを取得できることを確認してから、アンインストールします。

## アプリアイコンを差し替える

[`assets/app-icon.png`](../assets/app-icon.png) を差し替えたら、リポジトリ直下で ImageMagick を使って Windows 用の ICO を作り直します。生成した [`assets/app-icon.ico`](../assets/app-icon.ico) は実行ファイルとインストーラーで共用するため、PNG と一緒にコミットします。

```bash
magick assets/app-icon.png -depth 8 -define icon:auto-resize=256,64,48,40,32,24,20,16 assets/app-icon.ico
```

## GitHub Releases で配布する

**Actions → Release → Run workflow** で `dry_run` にチェックを入れると、次のバージョンと変更予定を確認できます。ビルド、コミット、タグの作成、公開は行いません。バージョンは日本時間で年の下 2 桁、月、その月の 100 から始まる連番を使います。

公開するときは既定のブランチを選び、`dry_run` のチェックを外してください。ワークフローは `Cargo.toml` と `Cargo.lock` のバージョンを更新し、コミットとタグをまとめてプッシュします。ブランチ保護などで更新が拒否されると、ビルドは始まりません。

プッシュに成功すると、そのタグからビルドしたインストーラー 2 個とアーカイブ 2 個、各ファイルのハッシュを記載した `SHA256SUMS-<version>.txt` がリリースに添付されます。

タグ作成後にビルドで失敗した場合は、同じ実行で失敗したジョブを再実行してください。新しい実行を開始すると次のバージョンが採番されます。公開結果と添付ファイルの照合結果は実行の Summary で確認できます。

## 手元の Mac で作る

リポジトリ直下で実行します。例では Cargo の出力先に `target` を指定しています。

```bash
version=$(awk -F '"' '/^version = / { print $2; exit }' Cargo.toml)
cargo build --locked --release --target-dir target --target aarch64-apple-darwin
sh packaging/package-macos.sh \
  target/aarch64-apple-darwin/release/skills-sync \
  "skills-sync-$version-macos-arm64.pkg"
```

## 手元の Windows で作る

Visual Studio Build Tools の C++ デスクトップ開発環境、Windows SDK、[mise](https://mise.jdx.dev/) が必要です。リポジトリ直下の PowerShell で実行します。mise が [mise.toml](../mise.toml) で指定した Rust と NSIS を用意します。

```powershell
mise install
mise exec -- cargo build --release --locked --target-dir target --target x86_64-pc-windows-msvc
./packaging/build-windows.ps1 -Script packaging/windows.nsi -Binary target/x86_64-pc-windows-msvc/release/skills-sync.exe
```

スクリプトは `makensis.exe /VERSION` の結果を mise の指定と照合し、リポジトリ直下に `skills-sync-<version>-windows-x64-setup.exe` を作ります。版が合わない場合は `mise which makensis.exe` で実行ファイルの場所を確認してください。

NSIS を更新するときは、`mise.toml` のタグを変更し、`mise lock -p windows-x64 -p macos-arm64 -p linux-x64` を実行します。[配布元のリリース](https://github.com/tauri-apps/binary-releases/releases)で Windows 用 ZIP の URL と SHA-256 を確認し、[mise.lock](../mise.lock) と照合してください。
