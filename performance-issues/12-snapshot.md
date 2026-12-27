# 複数の PC に同じカタログを送るときの JSON 生成と送信可能ハッシュの集計を共有する

スナップショット作成時に全カタログを JSON としてハッシュ計算器へ書いた後、実際の送信時には接続ごとにもう一度全体をバイト列にする。`send_files` は要求が空でも送信可能な全ハッシュの集合を作る。本文先行転送ではこの集合を同じ接続で2回作る。

例えば1万件の同じスナップショットを本文先行対応の3台に送れば、カタログのシリアライズは作成時を含め4回、ハッシュ集合の構築は6回になる。無変更で Hello の段階で終了する接続はこの集計に含めない。

## 再現と計測

1. 1万件のカタログを作り、1台と3台に送信する。受信側の全オブジェクトが揃っている場合と、マーカーのみ・補助ファイルも不足する場合を用意する。
2. カタログの JSON 化回数、集合構築回数、ピークメモリ、送信開始までの時間を測る。更新中に古いスナップショットを使う転送も含める。

## 改善案

要求が空なら集合と転送バッファを用意しない。非空の要求には、保留分を除去した配信カタログから作った索引を再利用する。JSON は遅延共有とストリーミングを比較し、待機時に大きなバッファを残さない方式を選ぶ。

## 完了条件

- [ ] 空の要求で集合構築0回。本文・補助の両段階で同じ索引を使い、同じカタログの同時送信で接続数分の JSON バッファを持たない。
- [ ] 配信対象外のハッシュの要求は拒否する。ダイジェスト、16 MiB の上限、送信順、旧版互換、配信停止を維持する。

## 関連箇所

[src/wire.rs L65-98](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/wire.rs#L65-L98) ・ [src/wire.rs L190-197](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/wire.rs#L190-L197) ・ [src/wire.rs L215-236](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/wire.rs#L215-L236) ・ [src/network.rs L122-152](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/network.rs#L122-L152) ・ [src/runtime.rs L404-424](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/runtime.rs#L404-L424)

関連テストは `encrypted_two_way_sync_deltas_restart_and_deletion`、`keyword_body_rules_filter_transfers`、`sync_guard_confirmation_is_durable_and_private_until_chosen`。
