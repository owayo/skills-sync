# Store 更新申請でアップロード用 ZIP 全体をメモリに保持する処理を見直す

Microsoft Store 対応ブランチの `upload` は MSIX を `io.BytesIO` 上の ZIP に格納し、`getvalue()` で得たバイト列をまとめて送信する。リクエスト開始時点で ZIP 全体がメモリ上にあり、必要なメモリが配布サイズに応じて増える。`getvalue()` が追加の全量コピーを行うかどうかは、この見積もりには含めていない。

## 再現と計測

1. 既存のローカル模擬サーバーでサイズの異なるテスト用パッケージを送信する。受信側は分割して読み、クライアントのメモリだけを計測する。
2. 最大常駐メモリ、一時ディスクの使用量、送信時間、送信した ZIP のサイズを記録する。送信途中の失敗時も確認する。

## 改善案

一定サイズを超えたらシーク可能な一時ファイルに ZIP を保存し、確定した長さを指定して分割して読み出す方法と比較する。実際のパッケージサイズに対してメモリ削減が小さければ現行の簡潔な実装を維持する。

## 完了条件

- [ ] 大きなパッケージで送信バッファの上限を確認する。ZIP 内のファイル名とバイト列、リクエストの形式を維持する。
- [ ] 実際の申請を送らずに検証する。失敗時に一時ファイルが残らず、既存の下書きとエラー表示の扱いを維持する。

## 関連箇所

[packaging/store/submit.py L73-83](https://github.com/owayo/skills-sync/blob/f09537fba957417e5fbe557c88169e67d5844274/packaging/store/submit.py#L73-L83) ・ [packaging/store/submit.py L220-227](https://github.com/owayo/skills-sync/blob/f09537fba957417e5fbe557c88169e67d5844274/packaging/store/submit.py#L220-L227) ・ [packaging/store/submit.py L319-335](https://github.com/owayo/skills-sync/blob/f09537fba957417e5fbe557c88169e67d5844274/packaging/store/submit.py#L319-L335)

関連テストは `test_an_update_changes_only_the_package_and_the_listing_text`、`test_a_failure_before_the_commit_removes_only_the_new_draft`、`test_a_broken_upload_does_not_reveal_its_address`。
