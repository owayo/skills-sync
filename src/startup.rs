use crate::i18n::msg;
use crate::runtime::{Layout, Settings};
use anyhow::{Context, Result};
use std::path::Path;

const ID: &str = "dev.skills-sync.desktop";

pub fn save(layout: &Layout, previous: &Settings, next: &Settings) -> Result<()> {
    let before = !previous.key.is_empty() && previous.auto_start;
    let changed = before != next.auto_start;
    // An isolated home must never change the signed-in user's login items.
    if !changed || std::env::var_os("SKILLS_SYNC_HOME").is_some() {
        return layout.save(next);
    }
    let exe = std::env::current_exe()?;
    register(&layout.home, &exe, next.auto_start).context(msg("error.start_login"))?;
    if let Err(error) = layout.save(next) {
        register(&layout.home, &exe, before).context(msg("error.undo_login"))?;
        return Err(error);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn register(home: &Path, exe: &Path, enable: bool) -> Result<()> {
    use std::fs;
    let agents = home.join("Library/LaunchAgents");
    let file = agents.join(format!("{ID}.plist"));
    if !enable {
        if file.try_exists()? {
            fs::remove_file(file)?;
        }
        return Ok(());
    }
    fs::create_dir_all(&agents)?;
    let mut tmp = tempfile::NamedTempFile::new_in(&agents)?;
    let job = serde_json::json!({
        "Label": ID,
        "ProgramArguments": [exe.to_str().context(msg("error.exe_path"))?, "--login"],
        "AssociatedBundleIdentifiers": [ID],
        "RunAtLoad": true,
    });
    plist::to_writer_xml(&mut tmp, &job)?;
    tmp.as_file().sync_all()?;
    tmp.persist(file)?;
    Ok(())
}

#[cfg(windows)]
fn register(_: &Path, exe: &Path, enable: bool) -> Result<()> {
    use windows_registry::CURRENT_USER;
    let key = CURRENT_USER.create(r"Software\Microsoft\Windows\CurrentVersion\Run")?;
    if enable {
        let path = exe.to_str().context(msg("error.exe_path"))?;
        let command = format!("\"{path}\" --login");
        anyhow::ensure!(command.encode_utf16().count() < 260, msg("error.long_path"));
        key.set_string(ID, command)?;
    } else if let Err(e) = key.remove_value(ID)
        && e.code().0 != 0x80070002u32 as i32
    {
        return Err(e.into());
    }
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn login_item_is_per_user_and_reversible() {
    let home = tempfile::tempdir().unwrap();
    let exe = home
        .path()
        .join("Example & Test.app/Contents/MacOS/skills-sync");
    register(home.path(), &exe, true).unwrap();
    let path = home.path().join(format!("Library/LaunchAgents/{ID}.plist"));
    let job = plist::Value::from_file(&path).unwrap();
    let keys = job.as_dictionary().unwrap();
    assert_eq!(keys["RunAtLoad"].as_boolean(), Some(true));
    let args = keys["ProgramArguments"].as_array().unwrap();
    assert_eq!(args[0].as_string(), exe.to_str());
    assert_eq!(args[1].as_string(), Some("--login"));
    register(home.path(), &exe, false).unwrap();
    register(home.path(), &exe, false).unwrap();
    assert!(!path.exists());
}
