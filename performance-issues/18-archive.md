# 履歴の退避でアーカイブ全体をメモリに展開してから再度 JSON 化する処理を省く

履歴件数または参照ファイル数が上限を超えると、古い履歴を分けて `archive_backups` に渡す。ここでファイル名用のハッシュを求めるため `serde_json::to_vec` で全体を一度展開し、続く `save_json` で同じ内容を再度シリアライズする。競合に複数のファイル一覧があるほど、一時的に必要なメモリが増える。

## 再現と計測

1. 通常の履歴2,049件での退避と、解決済みの複数の競合で参照ファイル数の合計が10万件を超える退避を比較する。未解決の履歴も混ぜる。
2. 退避対象の JSON サイズ、最大の一時確保、シリアライズ回数、保存完了までの時間を記録する。失敗後に同じ内容を再試行する。

## 改善案

一時ファイルへの書き込みと同時に出力バイト列をハッシュし、完了時に得た名前へ永続化する。先にメモリ削減だけを行う場合は、既存のスナップショット作成と同じくハッシュ計算器へ直接出力する。

## 完了条件

- [ ] アーカイブ全体と同じ長さの一時バイト列を作らない。従来と同じデータに対するファイル名と JSON が一致する。
- [ ] 未解決の競合は選択できる状態で残す。退避失敗時は旧台帳を維持し、再試行で重複や欠落を生じない。

## 関連箇所

[src/engine.rs L66-71](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/engine.rs#L66-L71) ・ [src/engine.rs L293-320](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/engine.rs#L293-L320) ・ [src/storage.rs L21-31](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/storage.rs#L21-L31) ・ [src/wire.rs L76-82](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/wire.rs#L76-L82)

関連テストは `sync_guard_confirmation_is_durable_and_private_until_chosen`、`previously_tracked_system_paths_are_detached_without_deletion`。
