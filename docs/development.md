# Development

[Back to README](../README.md) · [日本語](development.ja.md) · [Architecture decisions](adr/README.md) · [Report a vulnerability](../SECURITY.md)

Skills Sync is built with Rust and GPUI.

Install Xcode Command Line Tools on macOS. On Windows, install the C++ desktop workload in Visual Studio Build Tools, Git Bash and GNU Make. Clone the repository and run the remaining commands from its root.

```bash
git clone https://github.com/owayo/skills-sync.git
cd skills-sync
```

On Windows, use Git Bash to run Make. The install and MSIX targets start Windows PowerShell with its default module search path so it can find commands such as `Get-FileHash` even when you started Git Bash from PowerShell 7.

<!-- standard:dev:start -->
Requires [mise](https://mise.jdx.dev/). Tool versions are pinned in `mise.toml`.

```bash
make setup   # Install the toolchain (mise) and dependencies
make ci      # Run the same checks as CI (no changes)
```

| Command | Description |
|---|---|
| `make setup` | Install the toolchain (mise) and dependencies |
| `make build` | Build a debug binary |
| `make release` | Build a release binary |
| `make bundle` | Package the release build as an app |
| `make dev` | Launch the debug app |
| `make run` | Install the release app and launch it |
| `make test` | Run the tests |
| `make lint` | Run clippy with warnings as errors |
| `make fmt` | Format the code (rewrites files) |
| `make fmt-check` | Check the formatting (no changes) |
| `make check` | Run fmt-check and lint (no changes) |
| `make ci` | Run the same checks as CI (no changes) |
| `make install` | Install the release app to INSTALL_DIR |
| `make uninstall` | Remove the app from INSTALL_DIR |
| `make clean` | Remove build artifacts |

Run `make` to list every target. Releases are published from GitHub Actions (**Actions → Release → Run workflow**).
<!-- standard:dev:end -->

## Local installation and testing

The debug and test builds optimize BLAKE3 so verifying large files takes less time while the other computer waits. To test a 240 MiB transfer between two local peers in temporary folders, run `mise exec -- cargo test --locked stream_large_file -- --ignored`. This benchmark runs separately from `make ci`.

Run `make test-install` to test installation, update and removal in a temporary folder. To use the Rust toolchain on your PATH, run `make SYSTEM_TOOLS=1 build`.

`make install`, `make run` and `make dev` prepare the new build before asking the app at the selected destination to quit. They wait for it to exit before replacing it and launch the new build automatically, including on first install.

On macOS, Make installs in `/Applications` by default. If a copy in `~/Applications` is running, quit it before installing. Make leaves that copy in place. To launch the new copy at login, open its settings and turn [Start at login](configuration.md#start-at-login) off and back on.

To update a copy installed by an administrator, you need write access to the installation folder. If the existing app is read-only, Make keeps it in the same folder as a hidden backup named `.skills-sync.XXXXXXXX.app` and prints the exact path in the terminal.

Make reuses the existing local signing certificate when available. Set `CODESIGN_IDENTITY` to choose a certificate and run `make verify-sign` to verify the installed app.

On Windows, the default location is `%LOCALAPPDATA%\Programs\Skills Sync`. Choose a separate folder if you already use the Windows installer. On either platform you can set a custom destination, for example `make install INSTALL_DIR="$HOME/Applications"`. Use the same `INSTALL_DIR` when uninstalling.

## Build from source

To build without installing the app, use the Rust version in [mise.toml](../mise.toml). The following command writes the build to `target`.

```bash
mise exec -- cargo build --release --locked --target-dir target
```

On Windows, run `target\release\skills-sync.exe`. On macOS, create `Skills Sync.app` next to the executable with the command below. If you changed the Cargo output directory, pass the actual executable path.

```bash
sh packaging/bundle-macos.sh target/release/skills-sync
```

You can also run the CI workflow in GitHub Actions to get the apps and installers for both platforms without publishing a release. See the [packaging and verification guide](../packaging/README.md) (Japanese).

CI skips pushes and pull requests that change only `docs/**`, `README.md` or `README.*.md`. You can still start it manually.

Ubuntu reads the version from `Cargo.toml`. The macOS and Windows jobs then run independently. Each builds and tests the release binary, packages it in a portable archive and verifies an installer built from that archive. The macOS job first runs `make setup`, `make ci` and `make test-install`. Windows also checks the test MSIX and local updates. [ADR 0001](adr/0001-native-ci.md) explains why a successful job can upload its files while the other platform is still waiting for a runner.

## Homebrew cask

After verifying a published release, [Release](../.github/workflows/release.yml) runs the [cask update](../.github/actions/homebrew/action.yml) independently of the Microsoft Store job. The [manual workflow](../.github/workflows/homebrew.yml) uses the same action. It checks the Apple silicon archive against the published SHA-256 before updating the [cask](https://github.com/owayo/homebrew-skills-sync/blob/main/Casks/skills-sync.rb). Dry runs leave the tap unchanged.

Run `make test-homebrew` to test the update logic offline. Both `make ci` and the release checks run these tests. To sync the latest stable release again, run `gh workflow run homebrew.yml --ref main`. A matching cask needs no commit. The job rejects downgrades and checksum changes for the same version.

## Microsoft Store package

On Windows x64 with the Windows SDK, run `make store-check` in Git Bash. It builds an MSIX with a test identity, unpacks it, checks the executable, version, icons, license and startup task, then removes the package. It installs no apps or certificates. The `make ci` target includes `make test-store-submit`, which uses Python from mise and a local mock server. It needs no credentials.

On Windows x64, [Cargo](../.cargo/config.toml) links the C runtime into the executable. If the MSIX build reports a Visual C++ runtime DLL dependency from `dumpbin`, check whether `RUSTFLAGS` overrides the project configuration.

To build a submission package locally, copy Name, Publisher and PublisherDisplayName from [Product identity](https://partner.microsoft.com/ja-JP/dashboard/products/9PGDCPHHJK89/identity) into the environment variables listed in the [packaging guide](../packaging/README.md#github-の設定). Run `make store` to write an unsigned MSIX to `dist/store/`.

In **Release**, each `Package` job builds and verifies the archive and installer on the same runner. Select `dry_run` to check the test MSIX and both platforms’ packages and generate SHA-256 checksums. This skips publication and submission even though `store` defaults to on. For the first release, turn `store` off and submit the MSIX from the `store-msix` artifact in Partner Center. After the first publication, select `store` on `main` to submit the new package and [English and Japanese listing text](../packaging/store/listings.toml) once the GitHub release has been verified. The job waits for handoff to certification. Partner Center controls when an approved version goes live.

## Tests

Set `SKILLS_SYNC_HOME` to the absolute path of a test home directory to isolate sync folders and settings. This also prevents changes to the operating system's login settings. Tests use temporary folders and loopback connections.

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo test --release --locked stream_large_file -- --ignored
cargo test --release --locked benchmark_body_search -- --ignored --nocapture
cargo test --release --locked benchmark_unmanaged_folders -- --ignored --nocapture
```

The folder benchmark scans one skill with either 0 or 128 unrelated folders. It varies the previous scan's file count (0 or 8,192) without creating those files on disk. Each case prints seven timings in microseconds after a warm-up scan.
