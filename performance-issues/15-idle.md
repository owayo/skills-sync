# ローカル同期で変更を待つ間の100ミリ秒ごとの起床を減らす

同期ワーカーはコマンドを100 ms待ってから、別チャネルに届いたファイル変更を確認する。PC 間の通信を使わない設定でも、無操作時にこの待機が毎秒約10回満了する。逆にファイル変更だけでは待機が解除されず、連続書き込みをまとめる猶予時間の開始も次の確認まで遅れる。

このほかに、軽量モードは500 ms間隔で停止マーカーを確認し、通常のトレイ常駐は待機時に250 ms間隔で状態を確認する。実際の起床件数は OS のタイマー処理に左右される。

## 再現と計測

1. ローカル同期でトレイのみ・軽量モードをそれぞれ無操作で10分間動かし、ワーカーの待機満了回数、プロセスの CPU 時間、マーカーファイルの確認回数を計測する。
2. その後、保存、手動確認、一時停止、終了を行い、各操作がワーカーに伝わるまでの時間を測る。ネットワーク有効時も比較する。

## 改善案

コマンドと変更通知で同じ待機を解除できるようにする。ローカル同期時は定期確認、連続書き込みの猶予、復元待ちのうち最も近い期限を使う。通知の集約を維持してイベント数に応じてキューが増えないようにする。

## 完了条件

- [ ] ローカル同期の無操作時に一定間隔の100 msタイムアウトが続かない。変更と終了の通知で直ちに待機を解除できる。
- [ ] 連続通知中も確認が先延ばしにならず、書き込み途中の内容を送らない。復元の処理順とネットワーク応答を維持する。

## 関連箇所

[src/runtime.rs L442-466](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/runtime.rs#L442-L466) ・ [src/runtime.rs L487-506](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/runtime.rs#L487-L506) ・ [src/runtime.rs L600-615](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/runtime.rs#L600-L615) ・ [src/main.rs L80-99](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/main.rs#L80-L99) ・ [src/ui/desktop.rs L119-132](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/ui/desktop.rs#L119-L132) ・ [src/tray.rs L211-216](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/tray.rs#L211-L216)

関連テストは `continuous_notifications_allow_scans`、`burst_notifications_wait_for_completed_files`、`file_restores_during_change_delay_run_in_request_order`。
