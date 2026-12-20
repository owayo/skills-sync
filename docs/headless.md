# Run without the tray

[Back to README](../README.md) · [日本語](headless.ja.md)

Start syncing once in the GUI and quit without pausing. Run the executable with `--headless` to sync with saved settings and no window or tray icon.

To stop it, run the same executable with `--stop` from another terminal. This command also quits the app when it is running in the tray.

These examples use the default installer paths. For a local build, substitute the executable under `target/release`.

```bash
# macOS
"/Applications/Skills Sync.app/Contents/MacOS/skills-sync" --headless
"/Applications/Skills Sync.app/Contents/MacOS/skills-sync" --stop
```

```powershell
# Windows
& "$env:LOCALAPPDATA\Programs\Skills Sync\skills-sync.exe" --headless
& "$env:LOCALAPPDATA\Programs\Skills Sync\skills-sync.exe" --stop
```

Headless mode exits if a folder needs review or a deletion needs approval. Reopen the GUI to review the request.
