# 片方の PC だけで競合を保留したとき、同じカタログの再送と再照合を止める

A で保留中のスキルは配信用カタログから外れる。B がそのスキルの直前の確定版を持つと、両端末のダイジェストは一致しない。通常の除外と違い、A は B から来た確定版を受信カタログに残す。

`exchange` が既知として記録する条件は、受信した全項目が自分の配信用カタログにあること。A では保留中の1件がこの条件を満たさない。B 側だけが既知でも転送は省略されない。A が保留中の版より古い入力を無視しても、次の接続でまた両方向のカタログ交換と A の照合が起き得る。既存オブジェクト本体の再転送とは区別して測る。

## 再現と計測

1. A と B で同じ2スキルを同期する。既定の不可視文字除外は有効にする。A の2フォルダで、片方のスキルの同じ行を同時に異なる内容に編集し、A だけで保留させる。B は直前の確定版のままにする。
2. 同一のスナップショットを再利用する `pair_snapshots` で、受信と照合が完了してから次の接続を行う。3回分の `Update.remote`、転送量、照合回数を数える。毎回スナップショットを作る `pair` は既知情報を失うため使わない。
3. B の版を変更し、さらに A で版を選ぶ。どちらの変更も相手が検出できるか確認する。

## 改善案

保留対象を含めて照合と保存が成功した時点で、相手の ID とダイジェストを処理済みとして記録する。ローカルの保留状態・除外条件・相手の版が変わったら再評価する。受信段階だけで処理済みにすると、承認待ちや保存失敗後の再試行を失う。

## 完了条件

- [ ] 両者の状態が同じなら、照合成功後の再接続ではカタログの送受信とリモート由来の追加照合が0回になる。
- [ ] 保留版は第三の端末にも配信しない。相手の新しい編集、明示的な選択、保存失敗後の再試行を取りこぼさない。

## 関連箇所

[src/wire.rs L65-98](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/wire.rs#L65-L98) ・ [src/wire.rs L383-441](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/wire.rs#L383-L441) ・ [src/engine/conflicts.rs L239-251](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/engine/conflicts.rs#L239-L251) ・ [src/runtime.rs L584-595](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/runtime.rs#L584-L595) ・ [src/network.rs L174-194](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/network.rs#L174-L194)

関連テストは `sync_guard_ordered_rollback_is_private_until_selected`、`excluded_peer_ignores_remote_edits_and_deletions_without_repeated_transfers`、`sync_guard_confirmation_is_durable_and_private_until_chosen`。
