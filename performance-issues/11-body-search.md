# 不可視文字とキーワードの両方を調べる SKILL.md の二度読みと検索用の割り当てを減らす

不可視文字の自動除外と本文キーワードが有効なら、通常の SKILL.md を不可視文字検査で最後まで読み、`rewind` して検索する。4 MiB の本文でどちらも一致しなければ、1回の `file_match` が8 MiBを読む。`benchmark_body_search` は後半だけを測っている。

検索時は32 KiBごとに小文字化した文字列と `Vec<char>` を作り、NFC 変換後の窓ごとに各ルールの部分一致を調べる。ASCII 32 KiB のチャンクでは文字ベクタの要素だけで128 KiBになる。

## 再現と計測

1. 既存の ASCII・日英混在・日本語の4 MiBデータを使い、`file_match` と `body_match` の両方を測る。本文ルールは0、1、32件とし、先頭一致、末尾一致、不一致を比較する。
2. Read と Seek の計数ラッパーを使い、再読込量と rewind 回数を記録する。割り当て量と処理時間も別に測る。

## 改善案

1回の読み取りで2種類の判定を進める。キーワードが先に一致しても不可視文字の検査は継続する。文字列と文字ベクタの一時確保を減らし、ASCII が続く場合は後続の結合文字の影響がない部分だけを先に処理する。

## 完了条件

- [ ] 4 MiBの不一致ケースで検査時の読み取りが1回分になる。ルールなしのケースとメモリ上限も比較する。
- [ ] 先頭 BOM、不正 UTF-8、読み取り境界の結合文字、エラー、先にキーワードが見つかった後の不可視文字、ルールの優先順を維持する。

## 関連箇所

[src/model/exclusions.rs L213-251](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/model/exclusions.rs#L213-L251) ・ [src/model/exclusions.rs L261-300](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/model/exclusions.rs#L261-L300) ・ [src/model/exclusions/invisible.rs L21-66](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/model/exclusions/invisible.rs#L21-L66) ・ [src/tests.rs L2488-2507](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/tests.rs#L2488-L2507)

関連テストは `benchmark_body_search`、`body_rules_normalize_across_file_and_search_boundaries`、`body_rules_stop_at_a_confirmed_match_and_propagate_read_errors`、`invisible_rule_checks_unicode_across_reads_but_skips_plain_text_and_binary_assets`。
