# 無変更の同期でパス集合の再構築と検証済みカタログの全件検査を繰り返さないようにする

ファイル列挙後、各ルートの前回と今回のキーを `BTreeSet` に集め直し、各キーを複数のマップで検索する。照合後はカタログが同じ Arc のままでも、`validate` が全パス、親の表記、時計、サイズを再検査する。さらに削除対象の探索と生存件数の集計、ルート別のマーカー探索・反映判定が続く。

既存テストはカタログと履歴が共有されることを確認している。共有されていても、5万件・2ルートなら、前回と今回の和集合を作る入力だけで計20万キーになる。

## 再現と計測

1. 1,000件と5万件で無変更、1件変更、反映中断後の再試行を比較する。ファイル列挙部分と、列挙後の照合・検証・反映判定を別々に計測する。
2. 集合への入力数、パス検証回数、ピークメモリ、各段階の CPU 時間を記録する。削除記録の多いカタログでも試す。

## 改善案

既に整列された2つのマップを順に突き合わせ、全キーの中間集合を省く。検証済みで同一のカタログは検証結果を再利用し、削除数が閾値に届くときだけ割合計算用の生存件数を求める。

## 完了条件

- [ ] 無変更時に検証済みの同じカタログを全件再検証せず、中間集合のための全件割り当てもなくす。
- [ ] 新しい受信内容と変更後のカタログは検証する。カタログが同じでも、空の同期先への補完、書き込みの再試行、保留中の変更は省略しない。

## 関連箇所

[src/engine.rs L418-454](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/engine.rs#L418-L454) ・ [src/engine.rs L513-557](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/engine.rs#L513-L557) ・ [src/engine.rs L573-596](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/engine.rs#L573-L596) ・ [src/model.rs L227-272](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/model.rs#L227-L272) ・ [src/tests.rs L1502-1510](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/tests.rs#L1502-L1510)

関連テストは `unchanged_scan_shares_catalog_and_history`、`interrupted_marker_install_retries_without_stranding_helpers`、`missing_root_and_bulk_deletion_are_not_silently_accepted`。
