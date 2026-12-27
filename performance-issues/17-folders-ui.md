# 同期フォルダの候補列挙とパス検証を UI スレッドから分離する

「追加・変更」ではアクション処理の中でホームを列挙する。追加と適用でも `is_dir`、`try_exists`、`canonicalize` をその場で実行する。選択肢に応答の遅い外部ボリュームや共有フォルダがあると、結果が返るまで同じスレッドの描画や入力が待たされる可能性がある。

## 再現と計測

1. フォルダ列挙・検証をテスト用に差し替え、対象1件だけで処理を待機させる。候補を開く、追加、適用、キャンセルの各操作を試す。
2. 待機中に描画と入力が処理されるか、取り消した結果が遅れて画面や設定を変更しないかを確認する。通常のローカル構成でも比較する。

## 改善案

候補取得と検証をバックグラウンドに移し、結果を受け取るときに編集中の選択と一致するか確認する。適用の多重実行は防ぎ、遅い保存先があってもキャンセルできるようにする。

## 完了条件

- [ ] 候補取得や検証が止まっている間も画面が描画され、閉じる操作が完了する。キャンセル後に古い結果で設定を書き換えない。
- [ ] 予約領域、入れ子、重複ルート、リンク先変更の検証を保つ。同期開始時のエンジン側の再検証も残す。

## 関連箇所

[src/ui.rs L354-388](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui.rs#L354-L388) ・ [src/runtime.rs L71-103](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/runtime.rs#L71-L103) ・ [src/folders.rs L13-24](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/folders.rs#L13-L24) ・ [src/folders.rs L35-76](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/folders.rs#L35-L76) ・ [src/engine.rs L230-259](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/engine.rs#L230-L259)

関連テストは `profiles_are_opt_in_and_custom_folders_survive_restart`、`duplicate_roots_and_nested_symlinks_are_safe`、`rejected_root_preserves_observations_and_offline_edits`。
