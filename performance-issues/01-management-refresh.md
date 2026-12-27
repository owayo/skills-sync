# 個別除外したスキルが本文ルールにも一致すると、変更がなくても管理画面が再走査する

同期処理は個別除外済みの本文を開かず、管理画面は一致したルールを表示するためにその本文も調べる。二つの結果は正しくても異なる。ところが両方が同じ `settings.excluded_skills.body_hits` を更新し、`Dashboard::tick` は差があるたびに一覧の再取得を予約する。

例えば同期側の結果が空で、管理画面だけが `review` に一致する場合、同期報告を受けた直後は空、一覧更新後は再び `review` になる。次の同じ報告でまた差が生じる。再取得中は一覧が「スキャン中」に切り替わり、`manage` は操作を受け付けない。

## 再現と計測

1. 「スキル管理」で `review` を先に個別除外する。その後、同スキルの本文だけに含まれる語で「SKILL.md のみ」のルールを追加する。
2. ローカル同期を有効にして管理画面を開いたまま初回更新を待つ。ファイルを触らず、同じ同期報告を3回処理し、各回の間に一覧更新が完了するようにする。
3. 各回の同期用・表示用の一致キーと、`Manager::refresh` の開始回数を記録する。個別除外とルールが重ならない場合も比較する。

## 改善案

前回ワーカーが返した判定結果と今回の報告を比較する。管理画面専用に追加で得た一致は別に保持し、ルールや対象フォルダの世代が古い結果は破棄する。

## 完了条件

- [ ] 同じ報告を繰り返しても、初回完了後の追加走査は0回になる。実際の変更や明示的な更新は一覧に反映する。
- [ ] 個別除外中も一致ルールが画面に出る。同期側は個別除外ファイルを開かず、ロック中も他のスキルを同期できる。

## 関連箇所

[src/storage.rs L329-343](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/storage.rs#L329-L343) ・ [src/runtime.rs L291-306](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/runtime.rs#L291-L306) ・ [src/ui/desktop.rs L181-198](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/desktop.rs#L181-L198) ・ [src/ui/management.rs L270-302](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/management.rs#L270-L302) ・ [src/ui/management.rs L582-592](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/management.rs#L582-L592)

関連テストは `management_can_preview_body_rules_for_manually_excluded_skills`、`locked_marker_only_blocks_sync_when_the_body_needs_checking`、`inventory_refresh_tracks_installs_and_catalog_changes_but_not_idle_checks`。
