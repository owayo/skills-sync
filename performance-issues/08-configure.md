# 競合の扱いや接続先を変えるだけで同期エンジンを開き直す処理を減らす

競合の扱い、手動の接続先 IP、個別除外などは同じ `Configure` を送る。実行中のループは設定を返して終了し、次の `run` で台帳を読み、空の Scanner から除外判定を行い、監視と通信を作り直す。フォルダも本文ルールも変わらない設定でファイルキャッシュが失われる。表示言語や「除外中を非表示」はすでに別経路になっている。

## 再現と計測

1. 大きなスキル集合で同期が安定した後、競合モードだけを変更する。続けて手動接続先のみの変更、個別除外1件、フォルダ変更で比較する。
2. 台帳を開いた回数、本文再読込量、監視再登録と再接続回数、設定変更から次の編集が届くまでの時間を記録する。

## 改善案

変更項目に応じて反映範囲を分ける。競合モードはエンジンと次回通信の Hello、接続先は次回の接続処理に反映する。個別除外は監視条件と配信対象も一緒に変更できる場合に限り部分更新する。

## 完了条件

- [ ] 競合モード・手動接続先だけの変更で同期ルート全件の再読込と監視再登録が発生しない。変更したモードを相手が認識できる。
- [ ] 一時停止、グループ切替、ルート変更では古い配信が止まる。除外を変更しても前の条件で送信しない。復元の順序と削除承認を保つ。

## 関連箇所

[src/ui.rs L309-323](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui.rs#L309-L323) ・ [src/ui.rs L471-488](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui.rs#L471-L488) ・ [src/runtime.rs L331-350](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/runtime.rs#L331-L350) ・ [src/runtime.rs L427-474](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/runtime.rs#L427-L474) ・ [src/runtime.rs L522-526](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/runtime.rs#L522-L526) ・ [src/engine.rs L230-266](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/engine.rs#L230-L266)

関連テストは `sync_guard_safe_peer_checks_ordered_changes_but_accepts_explicit_file_restores`、`local_worker_fills_missing_files_when_a_rule_exception_is_enabled`、`file_restores_during_change_delay_run_in_request_order`。
