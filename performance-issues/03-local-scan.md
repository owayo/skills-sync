# 1ファイルの変更通知で全同期先を二重に巡回する処理を減らす

監視イベントにはパスがあるが、キューには変更の有無を示す `()` だけが入る。1ファイルの更新でも全同期先に対し、既定の不可視文字チェックと `Scanner::scan` がそれぞれフォルダを列挙し、ファイルの属性を取得する。本文やハッシュがキャッシュにあってもこの処理は残る。

平坦な構成で各ルートに1,000スキル、各10ファイル、除外なし、2ルートなら、1回の照合だけで `read_dir` は 2 × 2 × (1 + 1,000) = 4,004 回。ファイルに対する `symlink_metadata` はこの2箇所だけで4万回になる。通常は処理完了から30秒後に定期確認し、約300秒ごとの確認ではキャッシュも無効化する。

## 再現と計測

1. 100件と1,000件のスキルを用意し、各スキルに SKILL.md と補助ファイル9件を置く。初回同期後に、無変更、補助ファイル1件編集、連続保存、手動確認を比較する。
2. 実際の監視経路から、列挙回数、属性取得回数、本文読込量、通知から反映までの時間を測る。`Pc::scan` は毎回キャッシュを消すため通常巡回の代用にしない。

## 改善案

変更が特定できる通知はスキル名単位で集約し、同名の全コピーをまとめて確認する。対象不明、キューあふれ、ルート変更、監視失敗時は全件に戻す。全件確認時も列挙情報を共有できる範囲を調べる。

## 完了条件

- [ ] 通常の単一スキル編集で無関係なスキルのディレクトリを再帰列挙しない。定期・手動の全件確認で通知漏れを回収できる。
- [ ] 改名の移動元と移動先、マーカー削除後の追跡、走査中の変更・リンク差し替え、他のルートだけで一致した除外を扱える。連続通知時の待機上限も維持する。

## 関連箇所

[src/runtime.rs L442-473](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/runtime.rs#L442-L473) ・ [src/runtime.rs L600-633](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/runtime.rs#L600-L633) ・ [src/runtime.rs L669-673](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/runtime.rs#L669-L673) ・ [src/engine.rs L384-433](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/engine.rs#L384-L433) ・ [src/storage.rs L244-300](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/storage.rs#L244-L300) ・ [src/storage.rs L557-651](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/storage.rs#L557-L651)

関連テストは `continuous_notifications_allow_scans`、`burst_notifications_wait_for_completed_files`、`markerless_folders_only_keep_tracking_their_own_files`、`removing_the_marker_does_not_send_an_invisible_edit_from_a_tracked_helper`。
