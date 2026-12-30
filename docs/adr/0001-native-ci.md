# 0001. Build and verify installers on one runner per OS

[Index](README.md) · [日本語](#日本語)

**Accepted, 2026-12-30**

The macOS checks, release build and installer verification each needed a separate runner. In [CI run 52563854850](https://github.com/owayo/skills-sync/actions/runs/52563854850), the Windows build finished more than seven hours before the macOS build started. Both installers had to wait for all three jobs to finish.

In [CI](../../.github/workflows/ci.yml), keep version detection on Ubuntu. Run the macOS checks, including the local install test, on the Apple Silicon build runner. Each platform tests its own archive and installer with the [same action](../../.github/actions/installer/action.yml) used for releases. The two jobs can upload artifacts independently.

Serializing separate jobs would still require three macOS allocations. Moving all checks to Ubuntu would miss macOS-specific code and app installation. The combined job runs longer and a retry repeats the build. A Windows artifact alone says nothing about macOS. [Release](../../.github/workflows/release.yml) still requires both platforms and verifies all four files before publishing.

Revisit this decision if a platform needs a clean machine for installer tests or repeated builds cost more time than waiting for a second runner.

## 日本語

**2026年12月30日採用**

macOS では品質検査、リリース版のビルド、インストーラーの検証にそれぞれランナーが必要でした。[CI の実行例](https://github.com/owayo/skills-sync/actions/runs/52563854850)では、Windows のビルドが終わってから macOS のビルドが始まるまでに 7 時間以上かかりました。両 OS のビルドと品質検査がそろうまで、Windows のインストーラーも作れませんでした。

[CI](../../.github/workflows/ci.yml) では Ubuntu で版を読み取り、Apple Silicon のビルド用ランナーで品質検査とローカルインストールのテストを実行します。両 OS とも [Release と共通の処理](../../.github/actions/installer/action.yml)でアーカイブとインストーラーを検証し、検証が済んだ OS から成果物をアップロードします。

別々のジョブを直列に実行しても、macOS ランナーを 3 回確保する必要があります。検査をすべて Ubuntu に移すと、macOS 専用のコードとアプリのインストールを確認できません。処理をまとめるとジョブが長くなり、再実行時にはビルドもやり直します。片方の成果物だけでは両 OS の動作を確認できないため、[Release](../../.github/workflows/release.yml) では両 OS のジョブが成功し、配布物 4 件の検証が済んでから公開します。

インストーラーのテストに初期状態の環境が必要になったときや、再ビルドの時間がランナーの待ち時間を上回るようになったときに見直します。
