# 新規ファイルの取り込みで同じ内容を読む回数を減らす

既定の設定で、未登録の通常の UTF-8 ファイルを初めて取り込むと、不可視文字検査、元ファイルのハッシュ計算、一時ファイルへのコピーで元を3回読む。保存前の検証でも一時ファイルを1回読む。さらに別の空の同期先に反映すると、オブジェクトからのコピーと一時ファイルの再検証が加わる。

64 MiB の補助テキストなら、最初の取り込み側だけで 4 × 64 = 256 MiB 分の読み取りになる。NUL を含むバイナリでは不可視文字検査が早期終了できるため、同じ条件ではない。

## 再現と計測

1. 空の保存領域で64 MiBの通常テキストを追加し、元・オブジェクト・一時ファイル別に読み書きした量を測る。既存ハッシュと同じ内容の別ファイル、バイナリ、定期再検査でも測る。
2. 読み取り途中の書き換え、保存直前の差し替えもテストする。既存の `stream_large_file` はゼロで埋めたファイルなのでテキスト条件を追加する。

## 改善案

新規内容の取り込みではコピーとハッシュ計算を同じストリームで行う案を比較する。検査時に得た情報も、同一内容だと保証できる範囲で引き継ぐ。既存オブジェクトの再利用時に不要な一時書き込みが増えないかも測る。

## 完了条件

- [ ] 新規テキストの元ファイルの全量読み取りを少なくとも1回減らし、大きさに比例するメモリ確保をしない。
- [ ] 除外された内容を取り込まない。サイズ・ハッシュ・同時編集の確認、永続化、破損オブジェクトの検出を維持する。

## 関連箇所

[src/storage.rs L282-290](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/storage.rs#L282-L290) ・ [src/storage.rs L657-694](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/storage.rs#L657-L694) ・ [src/storage.rs L794-813](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/storage.rs#L794-L813) ・ [src/wire.rs L326-343](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/wire.rs#L326-L343)

関連テストは `stream_large_file`、`automatic_exclusion_covers_names_markers_and_helpers_before_copying`、`interrupted_marker_install_retries_without_stranding_helpers`。
