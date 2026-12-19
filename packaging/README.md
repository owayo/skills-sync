# インストーラーの作成

## 公開せずに試す

GitHub の **Actions → Desktop builds → Run workflow** でブランチを選びます。完了したら実行結果の Artifacts から `skills-sync-macos-universal.pkg` または `skills-sync-windows-x64-setup.exe` をダウンロードします。アプリを直接展開して使うための CPU 別アーカイブも同じ場所にあります。

macOS では 2 種類のアーカイブから実行ファイルを取り出し、`lipo` で 1 つにまとめます。Dock と Finder 用のアイコンは [512 px の PNG](../assets/app-icon.png) から生成し、署名前にアプリに組み込みます。アプリをアドホック署名した後、未署名のインストーラーを作ります。Apple の Developer ID による署名と公証は行いません。

検証ではパッケージを展開し、両方のアーキテクチャ、アプリの署名とバージョンを確認します。アイコンは組み込み時のファイルと照合し、標準解像度と Retina 用の画像が各サイズで揃っているか確認します。macOS ランナーでは起動を選択してインストールし、続けて起動を選択せずに上書きします。アプリはログイン中のユーザーとして起動します。コマンドラインからの標準インストールでは起動しません。

Windows では x64 版の ZIP に入っている実行ファイルを NSIS でパッケージ化します。Windows ランナーで新規インストール後にヘッドレス同期を起動し、上書き時に終了することを確認します。各回で実行ファイルのハッシュを元のファイルと照合し、スタートメニューのショートカットとバージョンを確認します。対話インストールでは完了画面で起動を選択でき、サイレントインストールでは終了したままになります。

GPUI はタイトルバーのアイコンを実行ファイルのリソース ID 1 から読み込みます。上書き後にこの ID で 16 px と 32 px のアイコンを取得できることを確認してから、アンインストールします。

## アプリアイコンを差し替える

[`assets/app-icon.png`](../assets/app-icon.png) を差し替えたら、リポジトリ直下で ImageMagick を使って Windows 用の ICO を作り直します。生成した [`assets/app-icon.ico`](../assets/app-icon.ico) は実行ファイルとインストーラーで共用するため、PNG と一緒にコミットします。

```sh
magick assets/app-icon.png -depth 8 -define icon:auto-resize=256,64,48,40,32,24,20,16 assets/app-icon.ico
```

## GitHub Releases で配布する

**Actions → Release → Run workflow** で `dry_run` にチェックを入れると、次のバージョンと変更予定を確認できます。ビルド、コミット、タグの作成、公開は行いません。バージョンは日本時間で年の下 2 桁、月、その月の 100 から始まる連番を使います。

公開するときは既定のブランチを選び、`dry_run` のチェックを外します。ワークフローは `Cargo.toml` と `Cargo.lock` のバージョンを更新し、コミットとタグをまとめてプッシュします。そのタグからビルドし、インストーラー 2 個、アーカイブ 3 個と `SHA256SUMS` を添付します。ブランチ保護などで更新が拒否された場合は、ビルド前に停止します。

タグ作成後にビルドで失敗した場合は、同じ実行で失敗したジョブを再実行してください。新しい実行を開始すると次のバージョンが採番されます。公開結果と添付ファイルの照合結果は実行の Summary で確認できます。

## 手元の Mac で作る

リポジトリ直下で実行します。例では Cargo の出力先に `target` を指定しています。

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
for arch in aarch64 x86_64; do
  cargo build --locked --release --target-dir target --target "$arch-apple-darwin"
done
sh packaging/package-macos.sh \
  target/aarch64-apple-darwin/release/skills-sync \
  target/x86_64-apple-darwin/release/skills-sync \
  skills-sync-macos-universal.pkg
```

## 手元の Windows で作る

Visual Studio Build Tools の C++ デスクトップ開発環境、Windows SDK、NSIS 3 が必要です。リポジトリ直下の PowerShell で実行します。

```powershell
cargo build --release --locked --target-dir target --target x86_64-pc-windows-msvc
$version = (Get-Content Cargo.toml | Select-String '^version = "([0-9.]+)"$' | Select-Object -First 1).Matches[0].Groups[1].Value
$binary = (Resolve-Path target/x86_64-pc-windows-msvc/release/skills-sync.exe).Path
$setup = Join-Path $PWD 'skills-sync-windows-x64-setup.exe'
& "${env:ProgramFiles(x86)}\NSIS\makensis.exe" "/DVERSION=$version" "/DBINARY=$binary" "/DOUTPUT=$setup" packaging/windows.nsi
```
