use crate::i18n::msg;
use crate::runtime::{Layout, Settings};
use anyhow::{Context, Result};
use std::path::Path;

const ID: &str = "dev.skills-sync.desktop";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginIssue {
    Missing,
    Other,
    Unreadable,
}

fn isolated() -> bool {
    std::env::var_os("SKILLS_SYNC_HOME").is_some()
}

// 保存した希望と実際の登録は分けて扱う。ほかの設定の保存で希望を消さない。
pub fn login_issue(
    layout: &Layout,
    settings: &Settings,
) -> Option<impl Future<Output = Option<LoginIssue>> + use<>> {
    let home = layout.home.clone();
    check_login(settings, isolated(), async move {
        registration(&home, &std::env::current_exe()?).await
    })
}

fn check_login<F: Future<Output = Result<Option<LoginIssue>>>>(
    settings: &Settings,
    isolated: bool,
    inspect: F,
) -> Option<impl Future<Output = Option<LoginIssue>> + use<F>> {
    if isolated || !settings.configured() || !settings.auto_start {
        return None;
    }
    Some(async move { inspect.await.unwrap_or(Some(LoginIssue::Unreadable)) })
}

pub async fn repair_login(layout: &Layout, issue: LoginIssue) -> Result<Option<LoginIssue>> {
    if isolated() {
        return Ok(None);
    }
    repair(&layout.home, &std::env::current_exe()?, issue)
        .await
        .context(msg("error.start_login"))
}

async fn repair(home: &Path, exe: &Path, issue: LoginIssue) -> Result<Option<LoginIssue>> {
    // 確認後に登録が変わっていれば、まず新しい状態を表示する。
    let current = registration(home, exe).await?;
    if current != Some(issue) {
        return Ok(current);
    }
    register(home, exe, true).await?;
    Ok(None)
}

pub async fn save(
    layout: &Layout,
    enable: bool,
    commit: impl FnOnce() -> Result<bool>,
) -> Result<()> {
    // 検証用ホームを指定したときは、実際のユーザーのログイン項目を変更しない。
    if isolated() {
        commit()?;
        return Ok(());
    }
    let exe = std::env::current_exe()?;
    change_login(enable, |on| register(&layout.home, &exe, on), commit).await
}

async fn change_login<F: Future<Output = Result<()>>>(
    enable: bool,
    mut change: impl FnMut(bool) -> F,
    commit: impl FnOnce() -> Result<bool>,
) -> Result<()> {
    change(enable).await.context(msg("error.start_login"))?;
    let saved = commit();
    // 保存失敗と、OS の応答待ちに初回設定が取り消された場合は元の登録に戻す。
    if !matches!(saved, Ok(true)) {
        change(!enable).await.context(msg("error.undo_login"))?;
    }
    saved.map(|_| ())
}

#[cfg(target_os = "macos")]
async fn registration(home: &Path, exe: &Path) -> Result<Option<LoginIssue>> {
    let file = home.join(format!("Library/LaunchAgents/{ID}.plist"));
    if !file.try_exists()? {
        return Ok(Some(LoginIssue::Missing));
    }
    let job: serde_json::Value = plist::from_file(file)?;
    let path = exe.to_str().context(msg("error.exe_path"))?;
    let active = job["Label"] == ID
        && job["ProgramArguments"] == serde_json::json!([path, "--login"])
        && job.get("Program").is_none()
        && job["RunAtLoad"] == true
        && job["Disabled"] != true;
    Ok((!active).then_some(LoginIssue::Other))
}

#[cfg(target_os = "macos")]
async fn register(home: &Path, exe: &Path, enable: bool) -> Result<()> {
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
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(windows)]
async fn packaged_task() -> Result<Option<windows::ApplicationModel::StartupTask>> {
    use windows::{
        ApplicationModel::StartupTask,
        Win32::{
            Foundation::{APPMODEL_ERROR_NO_PACKAGE, ERROR_INSUFFICIENT_BUFFER},
            Storage::Packaging::Appx::GetCurrentPackageFullName,
        },
        core::h,
    };
    let mut len = 0;
    // SAFETY: the size query writes only to len and takes no name buffer.
    match unsafe { GetCurrentPackageFullName(&mut len, None) } {
        APPMODEL_ERROR_NO_PACKAGE => Ok(None),
        ERROR_INSUFFICIENT_BUFFER => Ok(Some(StartupTask::GetAsync(h!("SkillsSyncLogin"))?.await?)),
        error => Err(windows::core::Error::from(error.to_hresult()).into()),
    }
}

#[cfg(windows)]
fn task_enabled(state: windows::ApplicationModel::StartupTaskState) -> bool {
    use windows::ApplicationModel::StartupTaskState as State;
    matches!(state, State::Enabled | State::EnabledByPolicy)
}

#[cfg(windows)]
fn run_command(exe: &Path) -> Result<String> {
    let path = exe.to_str().context(msg("error.exe_path"))?;
    Ok(format!("\"{path}\" --login"))
}

#[cfg(windows)]
async fn registration(_: &Path, exe: &Path) -> Result<Option<LoginIssue>> {
    use windows_registry::CURRENT_USER;
    if let Some(task) = packaged_task().await? {
        return Ok((!task_enabled(task.State()?)).then_some(LoginIssue::Missing));
    }
    match CURRENT_USER
        .open(RUN_KEY)
        .and_then(|key| key.get_string(ID))
    {
        Ok(command) => Ok((command != run_command(exe)?).then_some(LoginIssue::Other)),
        Err(e) if e.code().0 == 0x80070002u32 as i32 => Ok(Some(LoginIssue::Missing)),
        Err(e) => Err(e.into()),
    }
}

#[cfg(windows)]
async fn register(_: &Path, exe: &Path, enable: bool) -> Result<()> {
    use windows_registry::CURRENT_USER;
    // MSIX のインストール先は更新ごとに変わる。登録はパッケージに紐付ける。
    if let Some(task) = packaged_task().await? {
        let state = if enable {
            task.RequestEnableAsync()?.await?
        } else {
            task.Disable()?;
            task.State()?
        };
        anyhow::ensure!(task_enabled(state) == enable, msg("error.windows_startup"));
        return Ok(());
    }
    let key = CURRENT_USER.create(RUN_KEY)?;
    if enable {
        let command = run_command(exe)?;
        anyhow::ensure!(command.encode_utf16().count() < 260, msg("error.long_path"));
        key.set_string(ID, command)?;
    } else if let Err(e) = key.remove_value(ID)
        && e.code().0 != 0x80070002u32 as i32
    {
        return Err(e.into());
    }
    Ok(())
}

#[cfg(all(test, windows))]
#[test]
fn startup_tracks_windows_policy_and_user_choices() {
    use windows::ApplicationModel::StartupTaskState as State;
    assert!(task_enabled(State::Enabled));
    assert!(task_enabled(State::EnabledByPolicy));
    assert!(!task_enabled(State::Disabled));
    assert!(!task_enabled(State::DisabledByUser));
    assert!(!task_enabled(State::DisabledByPolicy));
}

#[cfg(test)]
fn ready<F: Future>(future: F) -> F::Output {
    use std::task::{Context, Poll, Waker};
    match std::pin::pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("unexpected pending operation"),
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn login_item_is_per_user_and_reversible() {
    let home = tempfile::tempdir().unwrap();
    let exe = home
        .path()
        .join("Example & Test.app/Contents/MacOS/skills-sync");
    ready(register(home.path(), &exe, true)).unwrap();
    let path = home.path().join(format!("Library/LaunchAgents/{ID}.plist"));
    let job = plist::Value::from_file(&path).unwrap();
    let keys = job.as_dictionary().unwrap();
    assert_eq!(keys["RunAtLoad"].as_boolean(), Some(true));
    let args = keys["ProgramArguments"].as_array().unwrap();
    assert_eq!(args[0].as_string(), exe.to_str());
    assert_eq!(args[1].as_string(), Some("--login"));
    ready(register(home.path(), &exe, false)).unwrap();
    ready(register(home.path(), &exe, false)).unwrap();
    assert!(!path.exists());
}

#[test]
fn login_check_respects_saved_preferences_and_isolation() {
    let mut settings = Settings::default();
    let never = || async { panic!("unexpected login check") };
    assert!(check_login(&settings, false, never()).is_none());
    settings.local_only = true;
    assert!(check_login(&settings, true, never()).is_none());
    settings.auto_start = false;
    assert!(check_login(&settings, false, never()).is_none());
    settings.auto_start = true;
    for issue in [None, Some(LoginIssue::Missing), Some(LoginIssue::Other)] {
        assert_eq!(
            ready(check_login(&settings, false, async { Ok(issue) }).unwrap()),
            issue
        );
    }
    assert_eq!(
        ready(check_login(&settings, false, async { anyhow::bail!("read failed") }).unwrap()),
        Some(LoginIssue::Unreadable)
    );
}

#[test]
fn login_check_yields_until_the_os_replies() {
    use std::{
        cell::Cell,
        task::{Context, Poll, Waker},
    };
    let settings = Settings {
        local_only: true,
        ..Settings::default()
    };
    let reply = Cell::new(false);
    let inspect = std::future::poll_fn(|_| {
        if reply.get() {
            Poll::Ready(Ok(Some(LoginIssue::Missing)))
        } else {
            Poll::Pending
        }
    });
    let mut check = std::pin::pin!(check_login(&settings, false, inspect).unwrap());
    let mut cx = Context::from_waker(Waker::noop());
    assert!(check.as_mut().poll(&mut cx).is_pending());
    reply.set(true);
    assert_eq!(
        check.as_mut().poll(&mut cx),
        Poll::Ready(Some(LoginIssue::Missing))
    );
}

#[test]
fn denied_or_uncommitted_changes_do_not_leave_a_new_login_item() {
    let calls = std::cell::RefCell::new(Vec::new());
    let change = |enable| {
        calls.borrow_mut().push(enable);
        std::future::ready(Ok(()))
    };
    assert!(ready(change_login(true, change, || anyhow::bail!("save failed"))).is_err());
    assert_eq!(calls.take(), [true, false]);
    ready(change_login(false, change, || Ok(false))).unwrap();
    assert_eq!(calls.take(), [false, true]);
    ready(change_login(true, change, || Ok(true))).unwrap();
    assert_eq!(calls.take(), [true]);
    let denied = |_| async { anyhow::bail!("denied") };
    assert!(ready(change_login(true, denied, || panic!("must not save"))).is_err());
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn reinstall_keeps_the_preference_but_requires_explicit_registration() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let exe = home.join("Skills Sync.app/Contents/MacOS/skills-sync");
    let layout = Layout {
        home: home.to_owned(),
        data: home.to_owned(),
        name: "Home".into(),
    };
    let settings = Settings {
        local_only: true,
        ..layout.load().unwrap()
    };
    layout.save(&settings).unwrap();
    let reopen =
        || ready(check_login(&layout.load().unwrap(), false, registration(home, &exe)).unwrap());

    ready(register(home, &exe, true)).unwrap();
    assert_eq!(reopen(), None);
    ready(register(home, &exe, false)).unwrap();
    assert_eq!(reopen(), Some(LoginIssue::Missing));
    assert!(layout.load().unwrap().auto_start);
    assert_eq!(
        ready(repair(home, &exe, LoginIssue::Missing)).unwrap(),
        None
    );
    assert_eq!(reopen(), None);

    // 画面を開いた後に別のコピーが登録されても、未登録のままとみなさない。
    let other = home.join("Other.app/Contents/MacOS/skills-sync");
    ready(register(home, &other, true)).unwrap();
    assert_eq!(
        ready(repair(home, &exe, LoginIssue::Missing)).unwrap(),
        Some(LoginIssue::Other)
    );
    assert_eq!(reopen(), Some(LoginIssue::Other));
    assert_eq!(ready(registration(home, &other)).unwrap(), None);
    assert_eq!(ready(repair(home, &exe, LoginIssue::Other)).unwrap(), None);
    assert_eq!(reopen(), None);
}
