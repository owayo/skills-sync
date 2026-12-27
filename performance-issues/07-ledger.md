# 1件の編集を別フォルダに反映するときの台帳全体の書き直しを減らす

編集を検出して別フォルダに書き込む場合、反映前の観測と新しいカタログを先に保存し、反映済みの観測をもう一度保存する。各段階で台帳が変わるため、両方で全体を JSON 化し、一時ファイルを `sync_all` して置換する。無変更の巡回は等値判定で保存を省けている。

合成した台帳で、1万件・2ルート・履歴1件なら1回約4.81 MiB、2回で約9.61 MiB。5万件なら合計約48.07 MiB になる。ASCII の `s00000/SKILL.md` 形式、各1,024バイト、時計1要素、64桁のハッシュ、更新時刻10桁、ルート `/A` と `/B`、変更分のみ編集元あり、空白なしの JSON を組み立てた試算。実際の保存量はパス長・履歴・時計で変わる。

## 再現と計測

1. 1,000、10,000、50,000件の同期を完了させ、1ルートの1件だけを編集して他方へ反映する。無変更と全ルート同時編集も対照にする。
2. 段階ごとのシリアライズ時間、書込量、同期フラッシュ時間、再起動時の復旧時間を測る。1回目の保存後とファイル反映中に中断させる。

## 改善案

反映予定と反映済みを区別する復旧手順を保ち、例えば観測差分を小さな追記記録で保存し、一定量で台帳へまとめる方式を比較する。旧形式の読み込みと途中終了からの復旧を先にテストする。

## 完了条件

- [ ] 1件の変更で全体を2回書かずに済む。無変更時は保存0回で、追記領域の成長にも上限がある。
- [ ] 中断後も未反映の変更を新しい編集と誤認せず、独立編集、削除承認、履歴、保留中の版が失われない。

## 関連箇所

[src/engine.rs L293-325](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/engine.rs#L293-L325) ・ [src/engine.rs L565-607](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/engine.rs#L565-L607) ・ [src/storage.rs L21-31](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/storage.rs#L21-L31) ・ [src/model.rs L187-206](https://github.com/owayo/skills-sync/blob/e65e3d1de639d9c9165d767e83345fa0d0dda30e/src/model.rs#L187-L206)

関連テストは `interrupted_install_does_not_turn_an_unseen_edit_into_a_successor`、`interrupted_marker_install_retries_without_stranding_helpers`、`unchanged_scan_shares_catalog_and_history`。
