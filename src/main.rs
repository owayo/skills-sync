#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

rust_i18n::i18n!("locales", fallback = "en");

mod activity;
mod engine;
mod folders;
mod i18n;
#[cfg(any(target_os = "macos", windows))]
mod icons;
mod model;
mod network;
mod runtime;
#[cfg(any(target_os = "macos", windows))]
mod startup;
mod storage;
#[cfg(test)]
mod tests;
#[cfg(any(target_os = "macos", windows))]
mod tray;
#[cfg(any(target_os = "macos", windows))]
mod ui;
mod wire;

use anyhow::{Context, Result};
use i18n::{Language, msg};
use std::fs::{self, File};

type Session = (File, runtime::Layout, runtime::Settings);

fn initialize(interactive: bool) -> Result<Option<Session>> {
    let layout = runtime::Layout::discover()?;
    fs::create_dir_all(&layout.data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&layout.data, fs::Permissions::from_mode(0o700))?;
    }
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(layout.data.join("app.lock"))?;
    if let Err(e) = lock.try_lock() {
        let marker = layout.data.join("headless.running");
        if interactive && layout.data.join("tray.running").try_exists()? {
            // A second launch should raise the existing window, even on Windows.
            if let Err(error) = File::create_new(layout.data.join("open.request"))
                && error.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(error.into());
            }
            return Ok(None);
        }
        if !interactive || !marker.try_exists()? {
            return Err(e).context(msg("error.running"));
        }
        // The headless worker completes any in-progress writes and gives the
        // single-instance lock to the interactive process before it takes over.
        fs::remove_file(marker)?;
        let started = std::time::Instant::now();
        while lock.try_lock().is_err() {
            anyhow::ensure!(started.elapsed().as_secs() < 10, msg("error.wait_worker"));
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    // Only the lock owner may clear markers left by a crashed process.
    for file in ["tray.running", "headless.running", "open.request"] {
        let path = layout.data.join(file);
        if path.try_exists()? {
            fs::remove_file(path)?;
        }
    }
    let settings = layout.load()?;
    settings.language.apply();
    Ok(Some((lock, layout, settings)))
}

fn headless() -> Result<()> {
    let (_lock, layout, settings) = initialize(false)?.context(msg("error.running_short"))?;
    anyhow::ensure!(settings.enabled, msg("error.start_first"));
    let marker = layout.data.join("headless.running");
    fs::write(&marker, [])?;
    let mut worker = runtime::Worker::start(layout, settings);
    while marker.try_exists()? {
        if let Some(report) = worker.reports.lock().unwrap().take() {
            if let Some(error) = report.error {
                fs::remove_file(&marker)?;
                anyhow::bail!("{error:#}");
            }
            if let Some(error) = report.network_error {
                eprintln!("{error}");
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    worker.stop();
    Ok(())
}

fn main() -> Result<()> {
    Language::System.apply();
    let arg = std::env::args_os().nth(1);
    let login = match arg.as_deref().and_then(|s| s.to_str()) {
        Some("--headless") => return headless(),
        Some("--login") => true,
        Some("--stop") => {
            let layout = runtime::Layout::discover()?;
            for file in ["headless.running", "tray.running"] {
                let marker = layout.data.join(file);
                if marker.try_exists()? {
                    fs::remove_file(marker)?;
                }
            }
            return Ok(());
        }
        _ => false,
    };
    #[cfg(any(target_os = "macos", windows))]
    match initialize(!login) {
        Ok(None) => {}
        Ok(Some((_, _, settings)))
            if login && (!settings.auto_start || settings.key.is_empty()) => {}
        Ok(Some(session)) => ui::launch(Ok(session), login),
        Err(e) if login => return Err(e),
        Err(e) => ui::launch(Err(e), false),
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    anyhow::bail!(msg("error.platform"));
    #[cfg(any(target_os = "macos", windows))]
    Ok(())
}
