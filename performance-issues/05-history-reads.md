# 過去の版との照合で同じ新しい本文を履歴件数分だけ読み直す処理を減らす

安全優先の上書き判定では、過去の同一パスを見つけるたびに `text::equivalent` を呼ぶ。ハッシュが違い、サイズが近く、実行属性が同じ正常な UTF-8 なら、比較の両側を開いて元のハッシュと改行正規化後のハッシュを計算する。毎回、比較する新しい版は同じになる。`Scanner::line_endings` が覚えるのは一致した組で、履歴の直接比較には使われない。

同じパスの異なる1 MiBの履歴が1,000件あり、最後まで一致しない場合、履歴ループだけで旧版1,000 MiBと新版1,000 MiBの論理読み取りが発生する。履歴に他のパスしかない場合も、変更パスごとに履歴を探索する。

## 再現と計測

1. 同じ長さの UTF-8 で末尾だけが異なる履歴を0、100、1,000件作る。更新日時の逆転や短縮判定を避け、どの旧版とも一致しない編集を加える。
2. 同一パスと別パスの履歴、LF と CRLF だけが違う過去版への復帰を比較する。ハッシュごとの open 回数と読込バイト数を測る。

## 改善案

照合1回の範囲で、検証に成功した正規化ダイジェストを Blob ごとに再利用する。履歴をパス別に引けるようにし、競合候補の中にだけ存在する版も含める。

## 完了条件

- [ ] 履歴ループでの新版のダイジェスト計算は最大1回。履歴件数を増やしても新版の読込量は増えない。
- [ ] 改行だけの違い、バイナリ、実行属性、破損した保存版を区別する。以前の内容に戻る変更は引き続き保留する。

## 関連箇所

[src/engine/conflicts.rs L62-93](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/engine/conflicts.rs#L62-L93) ・ [src/engine/conflicts.rs L109-120](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/engine/conflicts.rs#L109-L120) ・ [src/model/text.rs L23-74](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/model/text.rs#L23-L74) ・ [src/storage.rs L519-541](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/storage.rs#L519-L541) ・ [src/model.rs L500-503](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/model.rs#L500-L503)

関連テストは `sync_guard_ordered_rollback_is_private_until_selected`、`sync_guard_crlf_and_utf8_across_read_boundaries`、`sync_guard_first_contact_ignores_eol_but_not_binary_changes`。
