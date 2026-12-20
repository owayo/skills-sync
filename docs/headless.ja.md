# トレイを使わない軽量モード

[README に戻る](../README.ja.md) · [English](headless.md)

画面から一度同期を開始し、一時停止せずにアプリを終了してください。実行ファイルに `--headless` を付けて起動すると、ウィンドウとトレイアイコンを表示せずに保存済みの設定で同期します。

停止するには、別のターミナルで同じ実行ファイルに `--stop` を付けて実行します。このコマンドでトレイ常駐中のアプリも終了できます。

以下はインストーラーで導入した場合の例です。手元でビルドした場合は、`target/release` 以下にある実行ファイルのパスに置き換えてください。

```bash
# macOS
"/Applications/Skills Sync.app/Contents/MacOS/skills-sync" --headless
"/Applications/Skills Sync.app/Contents/MacOS/skills-sync" --stop
```

```powershell
# Windows
& "$env:LOCALAPPDATA\Programs\Skills Sync\skills-sync.exe" --headless
& "$env:LOCALAPPDATA\Programs\Skills Sync\skills-sync.exe" --stop
```

軽量モードでフォルダの確認や削除の承認が必要になると処理を終了します。画面から再度起動して内容を確認してください。
