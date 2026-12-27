# スキル管理の再描画で全件の除外判定と選択件数を集計し直さないようにする

一覧の行描画は仮想化されているが、サイドバーは再描画のたびに全スキルの除外状態を数える。フッターは絞り込み結果と選択集合を照合し、選択中の除外件数やコピー数も調べる。ルール一覧では一致件数も別途数える。検索でほぼ全件を隠しても、サイドバーの走査は残る。

一致しない名前ルールが32件、スキルが1万件の場合、サイドバーだけで最大32万回の名前ルール判定が1描画ごとに起きる。同期報告は一覧に変更がない場合も `cx.notify()` を呼ぶ。

## 再現と計測

1. 1万件、名前ルール0件と32件で、名前検索、全選択、1行の選択切替、ルール画面表示を行う。
2. 内容の変わらない報告を繰り返し、描画1回当たりのルール判定数と UI スレッドの時間を測る。更新日時順・期間指定も比較する。

## 改善案

一覧と除外条件が変わった時点で行ごとの判定と集計を更新する。選択集計は追加・解除時に更新し、検索は並び順が変わらない間、既存の順序を再利用する。表示と関係のない報告での再描画も減らす。

## 完了条件

- [ ] データの変化がない再描画で全件の除外判定を行わない。1件選択の変更で他の全件を再評価しない。
- [ ] 非表示になった除外項目の選択解除、検索外に残る選択、日付変更、ルール例外、確認画面の件数が従来と一致する。

## 関連箇所

[src/ui/management.rs L129-169](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/management.rs#L129-L169) ・ [src/ui/management.rs L893-941](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/management.rs#L893-L941) ・ [src/ui/management.rs L1087-1125](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/management.rs#L1087-L1125) ・ [src/ui/management.rs L1275-1312](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/management.rs#L1275-L1312) ・ [src/ui/management/rules.rs L247-264](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/management/rules.rs#L247-L264) ・ [src/ui/desktop.rs L181-197](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/desktop.rs#L181-L197)

関連テストは `sort_and_filter_use_the_latest_copy_and_keep_selections`、`hiding_exclusions_removes_only_excluded_selections_and_keeps_the_excluded_view`、`review_includes_selections_hidden_by_the_current_filter`。
