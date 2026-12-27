# PC 間で1件だけ更新したときに受信側が全ファイルの本文を再検査する負荷を減らす

ダイジェストが変わりカタログを交換すると、`fetch` は手元にあるハッシュの取得を省く。一方、その後の除外判定では既存オブジェクトも開いて `file_match` を呼ぶ。既定では補助ファイルも対象になる。SKILL.md 先行転送では2段階に分けるが、2段階を合わせると対象全体を調べる。

除外に一致しない UTF-8 テキストが 1,000 件 × 1 MiB あれば、1件だけの差でも受信側の本文検査は約1,000 MiB 分に及ぶ。これはアプリが読む論理量で、通信量や物理ディスク読取量とは異なる。

## 再現と計測

1. 2台に同じ1,000件を同期する。各ファイルは異なる内容とし、うち1件を同じ長さで変更する。初回、無変更の再接続、1件変更を分けて測る。
2. 受信バイト数に加え、既存・一時保存先別の open 回数、本文検査バイト数、相手側の応答待ち時間を記録する。先行転送あり・なしの両方で確認する。

## 改善案

検証済みの内容について、ハッシュ、マーカーか補助ファイルか、適用ルールの世代をキーにした上限付きの判定結果を再利用する。パス内の不可視文字と名前・例外はパスごとに評価する。既存オブジェクトの変更や欠損を検出できない場合は再検査する。

## 完了条件

- [ ] 温まった状態で1件変更すると、本文検査量は変更・未検査分に比例する。無変更の接続では従来どおり転送を省く。
- [ ] 同じハッシュを別名や別の役割で使う場合、ルール変更、破損時にも除外をすり抜けない。検査前に正式な保存領域へ移さない。

## 関連箇所

[src/wire.rs L248-304](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/wire.rs#L248-L304) ・ [src/wire.rs L306-326](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/wire.rs#L306-L326) ・ [src/wire.rs L411-422](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/wire.rs#L411-L422) ・ [src/model/exclusions.rs L213-235](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/model/exclusions.rs#L213-L235) ・ [src/model/exclusions/invisible.rs L18-65](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/model/exclusions/invisible.rs#L18-L65)

関連テストは `invisible_helper_filters_the_whole_incoming_skill_in_both_transfer_modes`、`keyword_body_rules_filter_transfers`、`keyword_body_rules_changed_peer`。
