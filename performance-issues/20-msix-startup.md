# MSIX 版の自動起動設定を確認する間も画面表示と同期開始を進める

Microsoft Store 対応ブランチの MSIX 版では、設定済みで自動起動が有効なとき、Dashboard の生成中に `StartupTask::GetAsync` を `join()` で待つ。ワーカーの生成もこの確認の後にある。自動起動の有効化時には `RequestEnableAsync` の完了も同期的に待つ。OS の応答が遅いと起動や画面操作にその待ち時間が加わる。

## 再現と計測

1. 起動項目の照会をテスト用の遅延処理に差し替え、初回描画、同期ワーカーの開始、照会の完了時刻を記録する。通常版、未設定、自動起動オフも比較する。
2. 有効化中のウィンドウ操作、拒否、設定保存失敗を確認する。検証用ホームでは本物の登録処理を呼ばないため、テスト用の実装で待ちを再現する。

## 改善案

起動時の状態照会を非同期にして UI と同期ワーカーの準備を進める。登録変更時は OS が要求する呼出元を保ち、完了を待つ間の重複操作と古い応答の適用を防ぐ。

## 完了条件

- [ ] 状態照会の完了前に画面表示と同期開始が可能になる。照会が遅れても設定画面に最新の結果が出る。
- [ ] OS やユーザーが無効化した状態、保存失敗時の復旧、再インストール後の明示的な修復と検証用ホームの分離を維持する。

## 関連箇所

[src/ui/desktop.rs L52-66](https://github.com/owayo/skills-sync/blob/f09537fba957417e5fbe557c88169e67d5844274/src/ui/desktop.rs#L52-L66) ・ [src/startup.rs L19-35](https://github.com/owayo/skills-sync/blob/f09537fba957417e5fbe557c88169e67d5844274/src/startup.rs#L19-L35) ・ [src/startup.rs L115-133](https://github.com/owayo/skills-sync/blob/f09537fba957417e5fbe557c88169e67d5844274/src/startup.rs#L115-L133) ・ [src/startup.rs L148-175](https://github.com/owayo/skills-sync/blob/f09537fba957417e5fbe557c88169e67d5844274/src/startup.rs#L148-L175) ・ [src/ui.rs L337-354](https://github.com/owayo/skills-sync/blob/f09537fba957417e5fbe557c88169e67d5844274/src/ui.rs#L337-L354)

関連テストは `startup_tracks_windows_policy_and_user_choices`、`login_check_respects_saved_preferences_and_isolation`。
