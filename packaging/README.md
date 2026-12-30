# インストーラーの作成

## 公開せずに試す

GitHub の **Actions → CI → Run workflow** でブランチを選びます。[OS ごとのジョブ](../docs/adr/0001-native-ci.md#日本語)で検証が済んだら、実行結果の Artifacts から `skills-sync-<バージョン>-macos-arm64.pkg` または `skills-sync-<バージョン>-windows-x64-setup.exe` をダウンロードします。アプリを直接展開して使うための CPU 別アーカイブも同じ場所にあります。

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

試行と本番は同時に実行できません。先に開始した実行が macOS ランナーを待っている間も、次の実行は待機します。

**Actions → Release → Run workflow** で `dry_run` をオンにすると、次のバージョンで両 OS のアーカイブとインストーラー、テスト用 MSIX を作って検証します。各 OS の `Package` ジョブでビルドとインストーラーの検査を続けて行い、`release` ジョブで配布物 4 件の SHA-256 を照合します。チェックサムは試行時も Artifacts と Summary で確認できます。コミット、タグの作成、GitHub Releases への公開、Store への接続は行いません。バージョンは日本時間で年の下 2 桁、月、その月の 100 から始まる連番を使います。

公開するときは `main` を選び、`dry_run` のチェックを外してください。`store` は既定でオンです。初回公開前や Microsoft Store への提出を見送る場合はオフにします。ワークフローは `Cargo.toml` と `Cargo.lock` のバージョンを更新し、コミットとタグをまとめてプッシュします。ブランチ保護などで更新が拒否されると、ビルドは始まりません。

各 OS のジョブはタグを取得し、版更新時のコミットと一致することを確認してからビルドします。検証が済むとインストーラー 2 個とアーカイブ 2 個、各ファイルのハッシュを記載した `SHA256SUMS-<バージョン>.txt` がリリースに添付されます。

タグ作成後にビルドで失敗した場合は、同じ実行で失敗したジョブを再実行してください。新しい実行を開始すると次のバージョンが採番されます。

`release-summary` ジョブはタグ名と検証済みファイルを Summary に出力します。各ジョブの成否に加え、Homebrew の更新と Microsoft Store への提出の結果もここで確認できます。

## Homebrew の Cask を更新する

正式版の公開と添付ファイルの検証が終わると、`store` の設定にかかわらず Release の **Update Homebrew cask** ジョブが動きます。[手動更新](../.github/workflows/homebrew.yml)と同じ[更新処理](../.github/actions/homebrew/action.yml)を使います。`dry_run` では tap に接続しません。

最新の正式版が今回のタグと一致することを確認し、`skills-sync-<バージョン>-aarch64-apple-darwin.tar.gz` の SHA-256 を同じ版の `SHA256SUMS-<バージョン>.txt` と照合します。[Cask](https://github.com/owayo/homebrew-skills-sync/blob/main/Casks/skills-sync.rb) の版とハッシュを更新すると、[tap の CI](https://github.com/owayo/homebrew-skills-sync/actions/workflows/test.yml) が Apple Silicon 搭載の Mac でインストール、署名、起動、アンインストールを確認します。

更新に失敗した場合は、原因を解消してから `gh workflow run homebrew.yml --ref main` で最新の正式版を再同期します。再リリースは不要です。すでに一致していれば変更しません。古い版への差し戻しや同じ版のハッシュ変更は拒否します。

書き込み用のデプロイキーは `owayo/homebrew-skills-sync` 専用です。秘密鍵は `owayo/skills-sync` の GitHub Actions 環境 `Homebrew` に `HOMEBREW_DEPLOY_KEY` として登録し、ブランチ `main` だけに使用を許可します。Release と手動更新はそれぞれのジョブでこの環境を指定します。鍵が空の場合は tap の取得前に停止するので、環境名とシークレットの設定を確認してください。

## Microsoft Store に提出する

### 初回提出

1. `main` で **Release** を実行します。`dry_run` と `store` は両方オフにします。GitHub Releases の公開後、実行結果の Artifacts から `store-msix` をダウンロードし、ZIP を展開します。署名前の MSIX は GitHub Releases の添付ファイルには含めません。
2. [Skills Sync の Partner Center](https://partner.microsoft.com/ja-JP/dashboard/products/9PGDCPHHJK89/overview) で申請を作成し、`skills-sync-<バージョン>-windows-x64.msix` をアップロードします。MSIX の版は `<バージョン>.0` です。対象は無料の x64 パッケージ 1 個です。
3. 配布市場、価格、プロパティ、年齢区分、プライバシー情報、スクリーンショット、[英語と日本語の掲載文](store/listings.toml)を確認して提出します。制限付き機能 `runFullTrust` の説明には、ユーザーが選んだフォルダ内のファイルを監視、読み書きし、通知領域で同期を続けるデスクトップアプリであることを記載します。[提出 API は初回の申請を Partner Center で作成する必要があります](https://learn.microsoft.com/en-us/windows/uwp/monetize/create-and-manage-submissions-using-windows-store-services)。

### 公開済みのアプリを更新する

`main` で `dry_run` をオフ、`store` をオンにして **Release** を実行します。GitHub Releases の添付ファイルを検証した後、`store` ジョブが公開中の申請を複製します。差し替えるのは MSIX と掲載文（説明、機能一覧、リリースノート）です。ジョブは審査に渡した時点で終了するため、審査結果と公開日時は Partner Center で確認してください。

画像やキーワードの変更、言語の追加には Partner Center を使います。価格、公開方法、プライバシー情報もここで管理します。手動で変更する版では `store` をオフにしてください。

下書きや審査中の申請がすでにある場合、ジョブはそれを変更せずに停止します。失敗したら Summary に記載された申請が未提出であることを確かめ、失敗したジョブだけを再実行してください。API が作成した申請を画面で編集すると、API から確定できなくなります。

### GitHub の設定

リポジトリの Actions 変数は [Partner Center の製品 ID](https://partner.microsoft.com/ja-JP/dashboard/products/9PGDCPHHJK89/identity) に合わせます。4 項目すべて未設定で `store` がオフの場合は、テスト用 MSIX だけを検証します。

| 変数 | 製品 ID の欄 |
|---|---|
| `STORE_PRODUCT_ID` | Store ID |
| `STORE_IDENTITY_NAME` | Package/Identity/Name |
| `STORE_PUBLISHER` | Package/Identity/Publisher（`CN=` を含む） |
| `STORE_PUBLISHER_DISPLAY_NAME` | Package/Properties/PublisherDisplayName |

手元で `make store` を実行するときは、表の下 3 項目を同名の環境変数に設定してください。

Environment `Microsoft Store` はブランチ `main` のみを許可し、タグを許可しません。提出に使う Entra アプリのテナント ID、クライアント ID、専用キーは、この環境の Secrets `AZURE_AD_TENANT_ID`、`AZURE_AD_APPLICATION_CLIENT_ID`、`AZURE_AD_APPLICATION_SECRET` に登録します。キーの期限が来る前に更新してください。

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

スクリプトは `makensis.exe /VERSION` の結果を mise の指定と照合し、リポジトリ直下に `skills-sync-<バージョン>-windows-x64-setup.exe` を作ります。版が合わない場合は `mise which makensis.exe` で実行ファイルの場所を確認してください。

NSIS を更新するときは、`mise.toml` のタグを変更し、`mise lock -p windows-x64 -p macos-arm64 -p linux-x64` を実行します。[配布元のリリース](https://github.com/tauri-apps/binary-releases/releases)で Windows 用 ZIP の URL と SHA-256 を確認し、[mise.lock](../mise.lock) と照合してください。
