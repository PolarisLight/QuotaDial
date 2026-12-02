use serde_json::{json, Value};
#[cfg(target_os = "macos")]
use std::{
    fs::File,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::process::CommandExt,
    },
    process::Command,
};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

const LOGIN_REQUIRED: &str = "请用 Claude 账号登录";
const USAGE_UNAVAILABLE: &str = "已登录，Claude 暂未返回额度";
static PROBE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const USAGE_ARGS: &[&str] = &["/usage", "--strict-mcp-config", "--tools", ""];

fn quiet_command(exe: &Path) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(exe);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command.kill_on_drop(true).stdin(Stdio::null());
    command
}

pub async fn login(exe: &Path) -> Result<(), String> {
    let mut command = quiet_command(exe);
    command
        .args(["auth", "login", "--claudeai"])
        .env("DISABLE_AUTOUPDATER", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match tokio::time::timeout(Duration::from_secs(300), command.status()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(_) => Err("Claude 网页授权未完成，请在浏览器中授权后重试。".into()),
        Err(_) => Err("Claude 网页授权已超时，请重新发起登录。".into()),
    }
}

pub async fn read(exe: &Path, cwd: PathBuf) -> Result<Value, &'static str> {
    let _permit = PROBE.try_lock().map_err(|_| "正在读取 Claude 额度")?;
    let status = tokio::time::timeout(
        Duration::from_secs(8),
        quiet_command(exe)
            .args(["auth", "status"])
            .stderr(Stdio::null())
            .output(),
    )
    .await
    .map_err(|_| "Claude 登录状态检查超时")?
    .map_err(|_| "无法读取 Claude 登录状态")?;
    let status: Value =
        serde_json::from_slice(&status.stdout).map_err(|_| "无法读取 Claude 登录状态")?;
    if status["loggedIn"] != true || status["authMethod"] != "claude.ai" {
        return Err(LOGIN_REQUIRED);
    }
    let exe = exe.to_owned();
    tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(&cwd).ok()?;
        if cwd.symlink_metadata().ok()?.is_symlink()
            || std::fs::read_dir(&cwd).ok()?.next().is_some()
        {
            return None;
        }
        probe(&exe, &cwd)
    })
    .await
    .map_err(|_| USAGE_UNAVAILABLE)?
    .ok_or(USAGE_UNAVAILABLE)
}

pub async fn poll(
    home: PathBuf,
    cwd: PathBuf,
    data: super::live_usage::LiveUsage,
    repository: std::sync::Arc<crate::storage::repository::AccountRepository>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
    mut settings: tokio::sync::watch::Receiver<crate::settings::AppSettings>,
) {
    while !*shutdown.borrow() {
        let enabled = settings.borrow().subscription_enabled("claude");
        let mut delay = Duration::from_secs(30);
        if enabled {
            if let Some(exe) = super::live_usage::provider_executable(&home, "claude") {
                match read(&exe, cwd.clone()).await {
                    Ok(value) => {
                        data.publish(&repository, "claude", value);
                        delay = settings
                            .borrow()
                            .account_refresh_duration()
                            .max(Duration::from_secs(300));
                    }
                    Err(status) => {
                        data.set_status(Some(status));
                        if status == USAGE_UNAVAILABLE {
                            delay = Duration::from_secs(300);
                        }
                    }
                }
            }
        }
        let deadline = tokio::time::Instant::now() + delay;
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => break,
                _ = shutdown.changed() => return,
                result = settings.changed() => {
                    if result.is_err() { return }
                    if settings.borrow().subscription_enabled("claude") != enabled { break }
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn probe(exe: &Path, cwd: &Path) -> Option<Value> {
    let (mut master, mut slave) = (-1, -1);
    let mut size = libc::winsize {
        ws_row: 48,
        ws_col: 150,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // A PTY gives Claude Code its ordinary interactive /usage panel.
    if unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    } != 0
    {
        return None;
    }
    let mut master = unsafe { File::from_raw_fd(master) };
    let slave = unsafe { File::from_raw_fd(slave) };
    // Do not pass the master's descriptor to Claude Code.
    if unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return None;
    }
    let writer = master.try_clone().ok()?;
    let mut command = Command::new(exe);
    command
        .args(USAGE_ARGS)
        .current_dir(cwd)
        .env("TERM", "xterm-256color")
        .env("DISABLE_AUTOUPDATER", "1")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .stdin(Stdio::from(slave.try_clone().ok()?))
        .stdout(Stdio::from(slave.try_clone().ok()?))
        .stderr(Stdio::from(slave))
        .process_group(0);
    let mut child = command.spawn().ok()?;
    drop(command);
    let sample = read_terminal(
        |chunk| {
            let mut poll = libc::pollfd {
                fd: master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            match unsafe { libc::poll(&mut poll, 1, 150) } {
                0 => Err(io::ErrorKind::TimedOut.into()),
                n if n < 0 => Err(io::Error::last_os_error()),
                _ => master.read(chunk),
            }
        },
        writer,
    );
    if !matches!(child.try_wait(), Ok(Some(_))) {
        // The process group was created for this probe and contains no user sessions.
        unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    }
    let _ = child.wait();
    sample
}

#[cfg(windows)]
fn probe(exe: &Path, cwd: &Path) -> Option<Value> {
    use portable_pty::{native_pty_system, CommandBuilder, PtySize};
    use std::sync::mpsc;

    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 48,
            cols: 150,
            pixel_width: 0,
            pixel_height: 0,
        })
        .ok()?;
    let mut reader = pair.master.try_clone_reader().ok()?;
    let writer = pair.master.take_writer().ok()?;
    let mut command = CommandBuilder::new(exe);
    command.args(USAGE_ARGS.iter().copied());
    command.cwd(cwd);
    command.env("TERM", "xterm-256color");
    command.env("DISABLE_AUTOUPDATER", "1");
    command.env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
    let mut child = pair.slave.spawn_command(command).ok()?;
    drop(pair.slave);

    let (sender, receiver) = mpsc::sync_channel(8);
    let reader_thread = std::thread::spawn(move || {
        let mut chunk = [0; 8192];
        while let Ok(count) = reader.read(&mut chunk) {
            if count == 0 {
                break;
            }
            if sender.send(chunk[..count].to_vec()).is_err() {
                // ConPTY can write final output while closing. Keep its pipe drained.
                let _ = io::copy(&mut reader, &mut io::sink());
                break;
            }
        }
    });
    let sample = read_terminal(
        |chunk| match receiver.recv_timeout(Duration::from_millis(150)) {
            Ok(bytes) => {
                chunk[..bytes.len()].copy_from_slice(&bytes);
                Ok(bytes.len())
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Err(io::ErrorKind::TimedOut.into()),
            Err(mpsc::RecvTimeoutError::Disconnected) => Ok(0),
        },
        writer,
    );
    drop(receiver);
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
    }
    let _ = child.wait();
    drop(pair.master);
    let _ = reader_thread.join();
    sample
}

fn read_terminal(
    mut read: impl FnMut(&mut [u8]) -> io::Result<usize>,
    mut writer: impl Write,
) -> Option<Value> {
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut bytes = Vec::new();
    let mut last = None;
    let mut trust_sent = false;
    let mut ready_at = None;
    let mut chunk = [0; 8192];
    while Instant::now() < deadline && bytes.len() < 512 * 1024 {
        let count = match read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                if ready_at.is_some_and(|when| Instant::now() >= when) {
                    break;
                }
                continue;
            }
            Err(_) => break,
        };
        bytes.extend_from_slice(&chunk[..count]);
        let output = terminal_text(&bytes);
        if !trust_sent
            && output
                .to_ascii_lowercase()
                .replace(' ', "")
                .contains("itrustthisfolder")
        {
            // This is QuotaDial's own empty directory, with no tools or MCP servers.
            if writer.write_all(b"\r").is_err() {
                break;
            }
            trust_sent = true;
        }
        if let Some(sample) = parse_panel(&output, chrono::Utc::now().timestamp_millis()) {
            if sample["windows"]
                .as_array()
                .is_some_and(|windows| windows.len() == 2)
            {
                ready_at.get_or_insert(Instant::now() + Duration::from_millis(450));
            }
            last = Some(sample);
        }
    }
    last
}

fn terminal_text(bytes: &[u8]) -> String {
    let mut text = Vec::with_capacity(bytes.len());
    let mut iter = bytes.iter().copied().peekable();
    while let Some(byte) = iter.next() {
        match byte {
            0x1b => match iter.next() {
                Some(b'[') => {
                    let mut parameter = Vec::new();
                    for byte in iter.by_ref() {
                        if (0x40..=0x7e).contains(&byte) {
                            if byte == b'C' {
                                let n = std::str::from_utf8(&parameter)
                                    .ok()
                                    .and_then(|value| value.parse::<usize>().ok())
                                    .unwrap_or(1)
                                    .min(150);
                                text.extend(std::iter::repeat(b' ').take(n));
                            }
                            break;
                        }
                        parameter.push(byte);
                    }
                }
                Some(b']') => {
                    while let Some(byte) = iter.next() {
                        if byte == 7 {
                            break;
                        }
                        if byte == 0x1b && iter.next_if_eq(&b'\\').is_some() {
                            break;
                        }
                    }
                }
                _ => {}
            },
            b'\r' => text.push(b'\n'),
            b'\n' | b'\t' | 0x20..=0xff => text.push(byte),
            _ => {}
        }
    }
    String::from_utf8_lossy(&text).into_owned()
}

fn parse_panel(output: &str, observed_at: i64) -> Option<Value> {
    let mut selected = None;
    let mut windows = serde_json::Map::new();
    for line in output.lines().map(str::trim) {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("current week (all models)") {
            selected = Some("seven_day");
        } else if lower.starts_with("curr") && lower.contains("session") {
            selected = Some("five_hour");
        } else if lower.starts_with("current week") || lower.starts_with("extra usage") {
            selected = None;
        }
        let Some(id) = selected else { continue };
        if let Some((past, _)) = lower.split_once("% used") {
            let percent: String = past
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            if let Ok(used) = percent.parse::<f64>() {
                if (0.0..=100.0).contains(&used) {
                    windows.insert(
                        id.into(),
                        json!({"id":id,"remaining":100.0-used,"resetsAt":0}),
                    );
                }
            }
        }
        if let Some((_, reset)) = lower.split_once("resets ") {
            let original = &line[line.len() - reset.len()..].trim_end_matches([')', ' ']);
            let normalized = original.replace(" at ", ", ");
            if let Some(window) = windows.get_mut(id) {
                window["resetsAt"] = json!(super::live_usage::reset_timestamp(
                    &normalized,
                    observed_at / 1000
                ));
            }
        }
    }
    (!windows.is_empty()).then(|| json!({
        "observedAt": observed_at, "source":"cli", "windows": windows.into_values().collect::<Vec<_>>()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_installed_claude_tui_and_ignores_model_specific_usage() {
        let output = "Curre t session\n██ 4% used\nCurrent week (all models)\n████ 52% used\nResets Dec 7 at 4am (Asia/Shanghai)\nCurrent week (Sonnet only)\n99% used";
        let observed = 1796155200_000;
        let value = parse_panel(output, observed).unwrap();
        assert_eq!(value["windows"][0]["remaining"], 96.0);
        assert_eq!(value["windows"][1]["remaining"], 48.0);
        assert!(value["windows"][1]["resetsAt"].as_i64().unwrap() > 0);
        assert!(parse_panel("You are using your subscription", observed).is_none());
    }
}
