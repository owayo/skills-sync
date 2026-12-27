# 変更履歴の版をプレビューするときに全ファイルの差分を描画ごとに作り直さないようにする

版の選択を開く時点で現在のファイル一覧を保持しているが、表示中も `skill_files` でパスと Blob を複製し、現在の内容と比較する。候補ごとの最終更新日時も全件から求める。

プレビューで表示するのは8件ずつだが、`skill_preview` は表示のたびに現行版と候補版の全キーを連結し、両方のマップを検索して差分集合を作り、追加・削除件数を再集計する。両版が1万件ずつなら、最初の8件を表示する前に2万件のキーを調べる。

## 再現と計測

1. 補助ファイルを含む1万件のスキルを用意し、差分が1件の場合と全件の場合で版のプレビューを開く。
2. 初回、同じ候補でのページ送り、変更を伴わない報告、別の候補への切替で、一覧複製数・差分計算回数・描画時間を比較する。

## 改善案

選択した候補と比較元の組ごとに、順序付きマップを一度突き合わせて差分行と件数を保持する。ページ送りでは必要な範囲だけを取り出す。カタログや保留中の版が変化したら再評価する。

## 完了条件

- [ ] 同一候補のページ送りと無変更の再描画では全件複製・差分集合の再構築が0回になる。
- [ ] 初回競合で比較元が空のケースも正しく表示する。閲覧中の外部編集を検出し、古いプレビューから復元できないことをエンジン側でも確認する。

## 関連箇所

[src/ui/history.rs L88-111](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/history.rs#L88-L111) ・ [src/ui/history.rs L273-325](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/history.rs#L273-L325) ・ [src/ui/history.rs L348-383](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/history.rs#L348-L383) ・ [src/model.rs L170-175](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/model.rs#L170-L175) ・ [src/engine/conflicts.rs L364-373](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/engine/conflicts.rs#L364-L373)

関連テストは `comparison_shows_what_restore_would_remove_and_add`、`sync_guard_pending_local_edits_invalidate_old_choices`、`skill_choice_checks_live_edits_exclusions_and_saved_objects_before_writing`。
