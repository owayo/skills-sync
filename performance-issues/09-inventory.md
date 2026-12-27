# スキル管理の更新で未変更の補助ファイルまで開き直す処理を減らす

管理画面の更新は `inventory` が全コピーを再帰的に調べた後で、空の `BodyCache` を作って別途 `resolve_rules` を呼ぶ。既定では補助ファイルも開くため、1件の変更で一覧を更新する場合でも前回の検査結果を使えない。処理中はプレビューなどの操作も受け付けない。

同期側の判定結果をそのまま使うと、個別除外したスキルに一致するルールの表示が欠ける。また、`inventory` は実体が同じルートをまとめるが、判定側には元のルート列が渡る。

## 再現と計測

1. 1,000スキルに各9件の補助テキストを置き、管理画面を開く。更新、1件編集後の自動更新、ルール保存後を別々に測る。
2. 列挙・open 回数、本文読込量、一覧が操作できない時間を記録する。実体が同じルートを2通りの表記で選択する場合も確認する。

## 改善案

管理画面の更新間で、フォルダ実体・ルール世代・ファイルの変更情報に対応する判定結果を保持する。列挙と判定のための属性取得をまとめる。同期側と異なる検査対象、明示的な再確認、読み取り失敗時の扱いを分ける。

## 完了条件

- [ ] 1件の変更に伴う自動更新で、無関係なコピーの本文は開かない。手動の完全再検査経路は残す。
- [ ] 手動除外中のルール表示、実体ごとの更新日時、変更のない行だけの選択引き継ぎ、削除直前の検証を維持する。

## 関連箇所

[src/ui/management.rs L270-330](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/management.rs#L270-L330) ・ [src/ui/management.rs L365-369](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/management.rs#L365-L369) ・ [src/storage/management.rs L64-143](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/storage/management.rs#L64-L143) ・ [src/storage.rs L303-344](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/storage.rs#L303-L344) ・ [src/ui/management.rs L528-546](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/management.rs#L528-L546)

関連テストは `inventory_groups_real_locations_and_uses_latest_file_per_copy`、`management_can_preview_body_rules_for_manually_excluded_skills`、`batch_stops_before_moving_anything_on_a_stale_selection`。
