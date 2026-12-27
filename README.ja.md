<p align="center">
  <img src="docs/images/app.png" width="128" alt="Skills Sync">
</p>

<h1 align="center">Skills Sync</h1>

<p align="center">
  Claude Code と Codex のスキルを、同じ PC のフォルダ間や Mac と Windows PC の間で自動同期するデスクトップアプリ
</p>

<!-- standard:badges:start -->
<h3 align="center">対応プラットフォーム</h3>

<p align="center">
  <img src="https://img.shields.io/badge/macOS-000000?logo=apple&amp;logoColor=white" alt="macOS">
  <img src="https://img.shields.io/badge/Windows-0078D6" alt="Windows">
</p>

<p align="center">
  <a href="https://github.com/owayo/skills-sync/actions/workflows/ci.yml"><img src="https://github.com/owayo/skills-sync/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="https://github.com/owayo/skills-sync/releases/latest"><img src="https://img.shields.io/github/v/release/owayo/skills-sync" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License"></a>
</p>

<p align="center">
  <a href="https://apps.microsoft.com/detail/9PGDCPHHJK89"><img src="https://get.microsoft.com/images/ja%20dark.svg" alt="Microsoft Store からダウンロード"></a>
</p>

<p align="center">
  <a href="README.md">English</a> |
  <a href="README.ja.md">日本語</a>
</p>
<!-- standard:badges:end -->

---

Mac で Claude Code の `~/.claude/skills/review/SKILL.md` を編集すると、Windows の Codex が使う `~/.agents/skills/review/SKILL.md` にも変更が届きます。専用サーバーや Git の操作は不要です。

## 機能

| やりたいこと | 操作 |
| --- | --- |
| 複数のプロファイルでスキルを共有する | 自動検出した[同期フォルダ](docs/usage.ja.md#同期フォルダを選ぶ)を選ぶか、任意のフォルダを追加します。 |
| 共有するスキルを絞る | PC ごとにスキルを選ぶか、名前や本文に含まれる[キーワードで除外](docs/usage.ja.md#キーワードで自動的に除外する)します。 |
| 不可視文字を確認する | [自動除外](docs/usage.ja.md#不可視文字を含むスキルの自動除外)は既定でオンです。確認済みのスキルだけを例外にできます。 |
| 古いスキルを整理する | 更新日時で絞り込み、保存先と内容を確認して[まとめて削除](docs/usage.ja.md#複数のスキルを削除する)できます。 |
| 編集前の内容に戻す | [変更履歴](docs/conflicts.ja.md)から復元する版を選びます。 |

## 動作環境

macOS（Apple Silicon）と Windows x64 に対応しています。複数の PC で同期するには、PC 同士が直接通信でき、両方で Skills Sync が起動している必要があります。

## インストール

Windows x64 版は、公開後に [Microsoft Store](https://apps.microsoft.com/detail/9PGDCPHHJK89) からもインストールできます。

Apple Silicon 搭載の Mac では [Homebrew](https://github.com/owayo/homebrew-skills-sync) でインストールできます。

```sh
brew install --cask owayo/skills-sync/skills-sync
```

Mac 版は Apple の公証を受けていません。初回起動時に macOS がアプリを開けない場合は、[Apple の案内](https://support.apple.com/ja-jp/102445)をご確認ください。

### GitHub Releases からダウンロード

<!-- standard:install:start -->
[GitHub Releases](https://github.com/owayo/skills-sync/releases/latest) の **Assets** からお使いの環境に合うファイルをダウンロードします。インストーラーを実行するか、アーカイブを展開してアプリを起動します。各リリースには、取得したファイルを確かめるための `SHA256SUMS-<バージョン>.txt` も添付しています。

| プラットフォーム | ファイル |
|---|---|
| macOS (Apple Silicon) | `skills-sync-<バージョン>-aarch64-apple-darwin.tar.gz` |
| macOS (Apple Silicon) | `skills-sync-<バージョン>-macos-arm64.pkg` |
| Windows (x86_64) | `skills-sync-<バージョン>-x86_64-pc-windows-msvc.zip` |
| Windows (x86_64) | `skills-sync-<バージョン>-windows-x64-setup.exe` |
<!-- standard:install:end -->

インストール後は macOS の「アプリケーション」か Windows のスタートメニューから Skills Sync を開きます。アーカイブを使う場合は[展開後の起動方法](docs/configuration.ja.md#インストーラーの設定)をご覧ください。

どちらのインストーラーも未署名で、Mac 用のパッケージは Apple の公証を受けていません。

## クイックスタート

初回は選んだフォルダのスキルを統合します。**その後は編集も削除も双方向に反映されます。**

スキル内のフォルダを同名のファイルに置き換えるとき、同期先に[同期対象外のファイル](docs/usage.ja.md#同期対象と上限)が残っていると、上書きを保留します。

1. 各 PC で **同期フォルダ → 追加・変更** を開きます。初期状態では `~/.claude/skills` が選ばれています。`~/.agents/skills` と `~/.codex/skills` は存在するものだけが選ばれます。
2. 同期先を選び、「選択を適用」を押します。`~/Tools/skills/review/SKILL.md` を共有するなら、選ぶのは `~/Tools/skills` です。
3. 同期を始める前に「スキル管理」を開き、[共有しないスキル](docs/usage.ja.md#スキルを除外する)のスイッチをオフにします。

### この PC 内だけで同期する

同期先を 2 か所以上選んだら、**この PC 内だけで同期 → 同期を開始** を押します。参加キーは不要です。後からほかの PC とも同期するには「接続設定」で[グループに参加](docs/configuration.ja.md#同期方法やグループを変更する)します。

### ほかの PC とも同期する

**参加キーを持つ人は、スクリプトを含むスキルの読み取り、書き換え、削除ができます。** 自分が管理する PC だけを参加させてください。

1. 1 台目で「新しいグループを作成」を押し、グループ番号を確認して「同期を開始」を選びます。
2. **同期状況 → 参加キーをコピー** で取得したキーを、信頼できる方法で 2 台目に渡します。
3. 2 台目でキーをコピーし、「参加キーを貼り付けて参加」を押します。グループ番号が一致したら「同期を開始」を選びます。
4. **同期状況 → グループの PC** で相手が「接続中」と表示されたら準備完了です。相手が見つからない場合は[接続設定](docs/configuration.ja.md#接続設定)を確認してください。

## 使い方

「スキル管理」で[保存先と最終更新日時](docs/usage.ja.md#保存先と最終更新日時を確認する)を確認できます。「プレビュー」を押すと、保存先ごとに `SKILL.md` を読めます。

[同名のスキル](docs/conflicts.ja.md#同名スキルの同期ルール)はファイルごとに同期します。初回に同じファイルの内容が競合すると、初期設定ではそのスキルの同期を保留します。「変更履歴」で[採用する版](docs/conflicts.ja.md#競合したスキルの版を選ぶ)をスキル単位で選んでください。

**ウィンドウを閉じても同期は続きます。** メニューバーや通知領域の[アイコン](docs/configuration.ja.md#トレイから同期を操作する)から一時停止や終了ができます。アイコンを表示せずに同期するには[軽量モード](docs/headless.ja.md)を使います。

## 設定

初期設定ではログイン時に自動で起動します。「設定」で[自動起動](docs/configuration.ja.md#pc-起動時に開始)や[表示言語](docs/configuration.ja.md#表示言語)を変更できます。

**設定と参加キーは `~/.skills-sync/settings.json` に平文で保存されます。** [設定と履歴のフォルダ](docs/configuration.ja.md#設定と履歴の保存場所)を別の PC にコピーしないでください。

データの保存と共有については[プライバシーポリシー](docs/privacy.ja.md)をご覧ください。

ソースからのビルドとテストは[開発ガイド](docs/development.ja.md)を参照してください。

## ライセンス

<!-- standard:license:start -->
[MIT](LICENSE)
<!-- standard:license:end -->
