# 選んだスキルの削除で無関係な本文の検査とキャッシュ破棄が続く処理を減らす

`remove_local` は新しい BodyCache で全ルートの除外条件を解決し、`move_to_trash` で選択内容を検証する。同期中の削除が成功すると、ワーカーは全件のハッシュ・本文判定・改行比較キャッシュを破棄する。その後の照合は残りのファイルも読み直し、管理画面も別途更新する。

選択した1件の安全確認と、残り全件の検査が連続する。特に大きな補助テキストを持つ他スキルが多いほど、削除確定から次の同期までの処理量が増える。

## 再現と計測

1. 同期済みの1,000スキルから1件を選び、同期中と一時停止中で削除する。選択に関係のないファイルの open・ハッシュ計算回数を、移動前、次の照合、画面更新に分けて数える。
2. 確認後に選択対象の本文ルール一致を変える場合と、別スキルを同時に削除する場合を試す。

## 改善案

移動前に必須の選択対象全コピーの再検証と、全体の除外状態の更新を区別する。無関係なキャッシュを引き継ぎ、移動したスキルと変更を検出した範囲だけを無効にする。判定の正しさを保証できないときは全件確認へ戻す。

## 完了条件

- [ ] 1件の削除だけを理由に残り全件のハッシュを再計算しない。選択件数に対する検証量を報告する。
- [ ] 削除範囲の変更は移動前に検出する。除外中の削除はこの PC に限り、別の大量削除には承認を求める。途中失敗時の復旧も維持する。

## 関連箇所

[src/engine.rs L155-197](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/engine.rs#L155-L197) ・ [src/storage/management.rs L174-205](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/storage/management.rs#L174-L205) ・ [src/runtime.rs L528-535](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/runtime.rs#L528-L535) ・ [src/storage.rs L513-517](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/storage.rs#L513-L517) ・ [src/ui/management.rs L600-625](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/management.rs#L600-L625)

関連テストは `removal_rechecks_the_exclusion_scope_and_preserves_the_ledger_on_failure`、`explicit_batch_confirmation_never_approves_unrelated_deletions`、`removing_body_excluded_copies_is_local_across_restart`。
