use crate::model::{
    data_dir, AppState, CatalogEntry, ManagedItem, Provider, ScanReport,
};
use crate::scanner::{scan_all_providers, search_winget_catalog};
use crate::startup::{append_log, CREATE_NO_WINDOW};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

pub enum WorkerCmd {
    ScanAll(AppState),
    UpgradeItem {
        item: ManagedItem,
        elevated: bool,
        silent: bool,
    },
    UpgradeAll {
        items: Vec<ManagedItem>,
        silent: bool,
    },
    InstallWinget {
        id: String,
        name: String,
        source: String,
        elevated: bool,
    },
    UninstallWinget {
        id: String,
        name: String,
    },
    SearchCatalog {
        query: String,
    },
}

pub enum WorkerEvent {
    ScanFinished(ScanReport),
    CatalogFinished(Result<Vec<CatalogEntry>, String>),
    LogLine(String),
    BusyChanged {
        busy: bool,
        label: String,
        progress: Option<(usize, usize)>,
    },
    ActionFinished {
        ok: bool,
        summary: String,
        rescan: bool,
    },
    CustomVersionUpdated {
        id: String,
        version: String,
    },
}

pub struct WorkerHandle {
    pub tx: Sender<WorkerCmd>,
    pub rx: Receiver<WorkerEvent>,
}

pub fn spawn_worker(ctx: egui::Context) -> WorkerHandle {
    let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
    let (ev_tx, ev_rx) = mpsc::channel::<WorkerEvent>();

    thread::spawn(move || {
        let send = |ev: WorkerEvent| {
            let _ = ev_tx.send(ev);
            ctx.request_repaint();
        };

        let log = |msg: &str| {
            append_log(msg);
            send(WorkerEvent::LogLine(msg.to_string()));
        };

        while let Ok(cmd) = cmd_rx.recv() {
            match cmd {
                WorkerCmd::ScanAll(state) => {
                    send(WorkerEvent::BusyChanged {
                        busy: true,
                        label: "Scanning installed apps and dev platforms...".to_string(),
                        progress: None,
                    });
                    log("Starting system scan (winget, rustup, dotnet, pwsh, python, node, go, git, gh, wsl, custom)...");
                    let report = scan_all_providers(&state);
                    log(&format!(
                        "Scan finished in {} ms: {} items, {} updates available, {} dev platform entries.",
                        report.duration_ms,
                        report.total_items,
                        report.updates_available,
                        report.dev_platforms_count
                    ));
                    for w in &report.warnings {
                        log(&format!("WARN: {w}"));
                    }
                    send(WorkerEvent::ScanFinished(report));
                    send(WorkerEvent::BusyChanged {
                        busy: false,
                        label: String::new(),
                        progress: None,
                    });
                }
                WorkerCmd::SearchCatalog { query } => {
                    send(WorkerEvent::BusyChanged {
                        busy: true,
                        label: format!("Searching winget catalog for \"{query}\"..."),
                        progress: None,
                    });
                    log(&format!("winget search \"{query}\""));
                    let res = search_winget_catalog(&query);
                    match &res {
                        Ok(list) => log(&format!("Catalog search returned {} results.", list.len())),
                        Err(e) => log(&format!("Catalog search error: {e}")),
                    }
                    send(WorkerEvent::CatalogFinished(res));
                    send(WorkerEvent::BusyChanged {
                        busy: false,
                        label: String::new(),
                        progress: None,
                    });
                }
                WorkerCmd::InstallWinget {
                    id,
                    name,
                    source,
                    elevated,
                } => {
                    send(WorkerEvent::BusyChanged {
                        busy: true,
                        label: format!("Installing {name}..."),
                        progress: Some((0, 1)),
                    });
                    let mut args = vec![
                        "install".to_string(),
                        "--id".to_string(),
                        id.clone(),
                        "--exact".to_string(),
                        "--accept-source-agreements".to_string(),
                        "--accept-package-agreements".to_string(),
                    ];
                    if !source.trim().is_empty() && source != "winget" {
                        args.push("--source".to_string());
                        args.push(source.clone());
                    }

                    let (ok, summary) = if elevated {
                        let cmd_line = ps_winget_line(&args);
                        match run_elevated_batch(&[cmd_line], &log) {
                            Ok(true) => (true, format!("Installed {name} (elevated).")),
                            Ok(false) => (false, format!("Elevated install of {name} reported errors.")),
                            Err(e) => (false, format!("Elevated install failed: {e}")),
                        }
                    } else {
                        let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
                        match run_streaming("winget", &arg_refs, &log) {
                            Ok((0, _)) => (true, format!("Installed {name}.")),
                            Ok((code, out)) => {
                                if needs_uac_fallback(code, &out) {
                                    log(&format!("{name} requires admin privileges; launching UAC prompt..."));
                                    let cmd_line = ps_winget_line(&args);
                                    match run_elevated_batch(&[cmd_line], &log) {
                                        Ok(true) => (true, format!("Installed {name} (elevated).")),
                                        Ok(false) => (false, format!("Elevated install of {name} failed.")),
                                        Err(e) => (false, format!("UAC launch failed: {e}")),
                                    }
                                } else {
                                    (false, format!("Install failed for {name} (exit {code})."))
                                }
                            }
                            Err(e) => (false, format!("Install error: {e}")),
                        }
                    };
                    send(WorkerEvent::BusyChanged {
                        busy: false,
                        label: String::new(),
                        progress: None,
                    });
                    send(WorkerEvent::ActionFinished {
                        ok,
                        summary,
                        rescan: ok,
                    });
                }
                WorkerCmd::UninstallWinget { id, name } => {
                    send(WorkerEvent::BusyChanged {
                        busy: true,
                        label: format!("Uninstalling {name}..."),
                        progress: Some((0, 1)),
                    });
                    let args = [
                        "uninstall",
                        "--id",
                        id.as_str(),
                        "--exact",
                        "--accept-source-agreements",
                    ];
                    let (ok, summary) = match run_streaming("winget", &args, &log) {
                        Ok((0, _)) => (true, format!("Uninstalled {name}.")),
                        Ok((code, _)) => (false, format!("Uninstall exited with code {code} for {name}.")),
                        Err(e) => (false, format!("Uninstall error: {e}")),
                    };
                    send(WorkerEvent::BusyChanged {
                        busy: false,
                        label: String::new(),
                        progress: None,
                    });
                    send(WorkerEvent::ActionFinished {
                        ok,
                        summary,
                        rescan: ok,
                    });
                }
                WorkerCmd::UpgradeItem {
                    item,
                    elevated,
                    silent,
                } => {
                    send(WorkerEvent::BusyChanged {
                        busy: true,
                        label: format!("Updating {}...", item.name),
                        progress: Some((0, 1)),
                    });
                    let (ok, summary, updated_custom) =
                        execute_single_upgrade(&item, elevated, silent, &log);
                    if let Some((cid, ver)) = updated_custom {
                        send(WorkerEvent::CustomVersionUpdated { id: cid, version: ver });
                    }
                    send(WorkerEvent::BusyChanged {
                        busy: false,
                        label: String::new(),
                        progress: None,
                    });
                    send(WorkerEvent::ActionFinished {
                        ok,
                        summary,
                        rescan: true,
                    });
                }
                WorkerCmd::UpgradeAll { items, silent } => {
                    let total = items.len();
                    if total == 0 {
                        send(WorkerEvent::ActionFinished {
                            ok: true,
                            summary: "No eligible updates to run.".to_string(),
                            rescan: false,
                        });
                        continue;
                    }

                    let mut std_items = Vec::new();
                    let mut uac_items = Vec::new();
                    for it in items {
                        if it.needs_elevation {
                            uac_items.push(it);
                        } else {
                            std_items.push(it);
                        }
                    }

                    let mut ok_count = 0usize;
                    let mut fail_count = 0usize;
                    let mut deferred_uac: Vec<ManagedItem> = uac_items;
                    let mut idx = 0usize;

                    for it in std_items {
                        idx += 1;
                        send(WorkerEvent::BusyChanged {
                            busy: true,
                            label: format!("Updating {idx}/{total}: {}...", it.name),
                            progress: Some((idx - 1, total)),
                        });
                        let (ok, msg, updated_custom) =
                            execute_single_upgrade_no_uac(&it, silent, &log);
                        if let Some((cid, ver)) = updated_custom {
                            send(WorkerEvent::CustomVersionUpdated { id: cid, version: ver });
                        }
                        if ok {
                            ok_count += 1;
                            log(&format!("OK: {msg}"));
                        } else if msg.contains("REQUIRES_UAC") {
                            log(&format!("Queued for single UAC batch: {}", it.name));
                            deferred_uac.push(it);
                        } else {
                            fail_count += 1;
                            log(&format!("FAIL: {msg}"));
                        }
                    }

                    if !deferred_uac.is_empty() {
                        let names: Vec<String> = deferred_uac.iter().map(|i| i.name.clone()).collect();
                        send(WorkerEvent::BusyChanged {
                            busy: true,
                            label: format!(
                                "Waiting for elevated UAC batch ({} apps)...",
                                deferred_uac.len()
                            ),
                            progress: Some((idx, total)),
                        });
                        log(&format!(
                            "Launching single elevated PowerShell batch for: {}",
                            names.join(", ")
                        ));
                        let cmds: Vec<String> = deferred_uac
                            .iter()
                            .filter_map(|it| elevated_command_for_item(it, silent))
                            .collect();
                        match run_elevated_batch(&cmds, &log) {
                            Ok(true) => {
                                ok_count += deferred_uac.len();
                            }
                            Ok(false) => {
                                fail_count += deferred_uac.len();
                            }
                            Err(e) => {
                                log(&format!("Elevated batch failed: {e}"));
                                fail_count += deferred_uac.len();
                            }
                        }
                    }

                    send(WorkerEvent::BusyChanged {
                        busy: false,
                        label: String::new(),
                        progress: None,
                    });
                    send(WorkerEvent::ActionFinished {
                        ok: fail_count == 0,
                        summary: format!(
                            "Batch complete: {ok_count} succeeded, {fail_count} failed."
                        ),
                        rescan: true,
                    });
                }
            }
        }
    });

    WorkerHandle { tx: cmd_tx, rx: ev_rx }
}

fn strip_spinner_line(line: &str) -> Option<String> {
    let seg = line.rsplit('\r').next().unwrap_or(line).trim();
    if seg.is_empty() {
        return None;
    }
    if seg.len() <= 2 && seg.chars().all(|c| "-\\|/\u{2588}\u{2592}\u{2591}".contains(c)) {
        return None;
    }
    Some(seg.to_string())
}

fn run_streaming<F>(program: &str, args: &[&str], log: &F) -> Result<(i32, String), String>
where
    F: Fn(&str),
{
    log(&format!("> {program} {}", args.join(" ")));
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to launch {program}: {e}"))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (line_tx, line_rx) = mpsc::channel::<String>();

    let h_out = stdout.map(|out| {
        let tx = line_tx.clone();
        thread::spawn(move || {
            let reader = BufReader::new(out);
            for line in reader.lines().map_while(Result::ok) {
                if let Some(clean) = strip_spinner_line(&line) {
                    let _ = tx.send(clean);
                }
            }
        })
    });

    let h_err = stderr.map(|err| {
        let tx = line_tx.clone();
        thread::spawn(move || {
            let reader = BufReader::new(err);
            for line in reader.lines().map_while(Result::ok) {
                if let Some(clean) = strip_spinner_line(&line) {
                    let _ = tx.send(clean);
                }
            }
        })
    });
    drop(line_tx);

    let mut combined = String::new();
    while let Ok(line) = line_rx.recv() {
        log(&line);
        combined.push_str(&line);
        combined.push('\n');
    }

    if let Some(h) = h_out {
        let _ = h.join();
    }
    if let Some(h) = h_err {
        let _ = h.join();
    }

    let status = child
        .wait()
        .map_err(|e| format!("Failed waiting for {program}: {e}"))?;
    Ok((status.code().unwrap_or(-1), combined))
}

fn needs_uac_fallback(code: i32, out: &str) -> bool {
    let low = out.to_ascii_lowercase();
    code == -2147009240 // 0x80073d28
        || code == -2147024891 // 0x80070005
        || low.contains("0x80073d28")
        || low.contains("0x80070005")
        || low.contains("administrator privileges")
        || low.contains("requires elevation")
        || low.contains("run as administrator")
}

fn winget_upgrade_args(id: &str, source: &str, silent: bool) -> Vec<String> {
    let mut args = vec![
        "upgrade".to_string(),
        "--id".to_string(),
        id.to_string(),
        "--exact".to_string(),
        "--accept-source-agreements".to_string(),
        "--accept-package-agreements".to_string(),
    ];
    if source == "msstore" {
        args.push("--source".to_string());
        args.push("msstore".to_string());
    }
    if silent {
        args.push("--silent".to_string());
    }
    args
}

fn ps_escape(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn ps_winget_line(args: &[String]) -> String {
    let quoted: Vec<String> = args.iter().map(|a| ps_escape(a)).collect();
    format!("& winget {}", quoted.join(" "))
}

fn elevated_command_for_item(item: &ManagedItem, silent: bool) -> Option<String> {
    match item.provider {
        Provider::Wsl => Some("& wsl --update".to_string()),
        Provider::CustomCommand => item.update_command.clone(),
        _ => {
            if let Some(wid) = item.winget_id.as_deref() {
                let args = winget_upgrade_args(wid, &item.source, silent);
                Some(ps_winget_line(&args))
            } else if item.provider.is_winget_managed() {
                let args = winget_upgrade_args(&item.id, &item.source, silent);
                Some(ps_winget_line(&args))
            } else {
                None
            }
        }
    }
}

fn execute_single_upgrade<F>(
    item: &ManagedItem,
    force_elevated: bool,
    silent: bool,
    log: &F,
) -> (bool, String, Option<(String, String)>)
where
    F: Fn(&str),
{
    if force_elevated || item.provider == Provider::Wsl {
        if let Some(cmd_line) = elevated_command_for_item(item, silent) {
            return match run_elevated_batch(&[cmd_line], log) {
                Ok(true) => (true, format!("Updated {} (elevated).", item.name), None),
                Ok(false) => (false, format!("Elevated update failed for {}.", item.name), None),
                Err(e) => (false, format!("Elevated launch error: {e}"), None),
            };
        }
    }

    let (ok, msg, custom) = execute_single_upgrade_no_uac(item, silent, log);
    if !ok && msg.contains("REQUIRES_UAC") {
        log(&format!("{} needs admin rights; retrying with UAC prompt...", item.name));
        if let Some(cmd_line) = elevated_command_for_item(item, silent) {
            return match run_elevated_batch(&[cmd_line], log) {
                Ok(true) => (true, format!("Updated {} (elevated).", item.name), custom),
                Ok(false) => (false, format!("Elevated update failed for {}.", item.name), custom),
                Err(e) => (false, format!("Elevated launch error: {e}"), custom),
            };
        }
    }
    (ok, msg, custom)
}

fn execute_single_upgrade_no_uac<F>(
    item: &ManagedItem,
    silent: bool,
    log: &F,
) -> (bool, String, Option<(String, String)>)
where
    F: Fn(&str),
{
    match item.provider {
        Provider::Rustup => {
            let _ = run_streaming("rustup", &["self", "update"], log);
            match run_streaming("rustup", &["update"], log) {
                Ok((0, _)) => (true, "Rust toolchain updated via rustup.".to_string(), None),
                Ok((code, _)) => (false, format!("rustup update exited with {code}."), None),
                Err(e) => (false, e, None),
            }
        }
        Provider::NodeNpm => {
            let npm = if cfg!(windows) { "npm.cmd" } else { "npm" };
            match run_streaming(npm, &["update", "-g"], log) {
                Ok((0, _)) => (true, "Global npm packages updated.".to_string(), None),
                Ok((code, _)) => (false, format!("npm update -g exited with {code}."), None),
                Err(e) => (false, e, None),
            }
        }
        Provider::Python => {
            log("Listing outdated global pip packages (project virtualenvs are untouched)...");
            match run_streaming("python", &["-m", "pip", "list", "--outdated"], log) {
                Ok((0, _)) => (
                    true,
                    "Listed outdated global pip packages in Logs.".to_string(),
                    None,
                ),
                Ok((code, _)) => (false, format!("pip check exited with {code}."), None),
                Err(e) => (false, e, None),
            }
        }
        Provider::Wsl => (false, "REQUIRES_UAC".to_string(), None),
        Provider::GitHubRelease | Provider::GantryFeed => {
            let Some(url) = item.download_url.as_deref() else {
                return (false, format!("No download URL available for {}.", item.name), None);
            };
            let dl_dir = std::env::temp_dir().join("GantrySystemEdition");
            let _ = fs::create_dir_all(&dl_dir);
            let file_name = url
                .split('/')
                .next_back()
                .filter(|s| !s.is_empty() && s.contains('.'))
                .unwrap_or("installer.bin")
                .split('?')
                .next()
                .unwrap_or("installer.bin");
            let dest = dl_dir.join(file_name);
            let dest_str = dest.to_string_lossy().to_string();

            match run_streaming(
                "curl.exe",
                &["-fSL", "--retry", "2", "-o", &dest_str, url],
                log,
            ) {
                Ok((0, _)) if dest.exists() => {
                    log(&format!("Downloaded to {dest_str}"));
                    open_shell_path(&dest);
                    let custom_ver = item
                        .available_version
                        .clone()
                        .map(|v| (item.id.clone(), v));
                    (
                        true,
                        format!("Downloaded and opened {file_name} for {}.", item.name),
                        custom_ver,
                    )
                }
                Ok((code, _)) => (false, format!("Download failed (curl exit {code})."), None),
                Err(e) => (false, format!("Download error: {e}"), None),
            }
        }
        Provider::CustomCommand => {
            let Some(cmd_str) = item.update_command.as_deref() else {
                return (false, "No custom update command configured.".to_string(), None);
            };
            match run_streaming("cmd.exe", &["/C", cmd_str], log) {
                Ok((0, _)) => (true, format!("Ran custom updater for {}.", item.name), None),
                Ok((code, _)) => (false, format!("Custom command exited with {code}."), None),
                Err(e) => (false, e, None),
            }
        }
        _ => {
            let Some(wid) = item.winget_id.as_deref().or(if item.provider.is_winget_managed() {
                Some(item.id.as_str())
            } else {
                None
            }) else {
                return (
                    false,
                    format!("{} is not managed by winget; use Catalog / Add to adopt it.", item.name),
                    None,
                );
            };

            let args = winget_upgrade_args(wid, &item.source, silent);
            let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            match run_streaming("winget", &arg_refs, log) {
                Ok((0, _)) => (true, format!("Updated {}.", item.name), None),
                Ok((code, out)) => {
                    if needs_uac_fallback(code, &out) {
                        (false, "REQUIRES_UAC".to_string(), None)
                    } else {
                        (false, format!("winget upgrade failed for {} (exit {code}).", item.name), None)
                    }
                }
                Err(e) => (false, e, None),
            }
        }
    }
}

fn temp_script_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("GantrySystemEdition");
    let _ = fs::create_dir_all(&dir);
    dir
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn run_elevated_batch<F>(commands: &[String], log: &F) -> Result<bool, String>
where
    F: Fn(&str),
{
    if commands.is_empty() {
        return Ok(true);
    }

    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let dir = temp_script_dir();
        let stamp = chrono::Utc::now().timestamp_millis();
        let ps1_path = dir.join(format!("elevated_{stamp}.ps1"));
        let res_path = dir.join(format!("elevated_{stamp}.done"));
        let log_path = dir.join(format!("elevated_{stamp}.log"));

        let mut script = String::new();
        script.push_str("$ErrorActionPreference = 'Continue'\r\n");
        script.push_str(&format!(
            "Start-Transcript -Path {} -Force | Out-Null\r\n",
            ps_escape(&log_path.to_string_lossy())
        ));
        script.push_str("$anyFail = $false\r\n");
        for c in commands {
            script.push_str(&format!(
                "Write-Host '>>> {}' -ForegroundColor Cyan\r\n",
                c.replace('\'', "''")
            ));
            script.push_str(c);
            script.push_str("\r\n");
            script.push_str("if ($LASTEXITCODE -ne 0) { $anyFail = $true; Write-Host \"Command exited with $LASTEXITCODE\" -ForegroundColor Yellow }\r\n");
        }
        script.push_str("Stop-Transcript | Out-Null\r\n");
        script.push_str(&format!(
            "Set-Content -Path {} -Value ($(if ($anyFail) {{ 'FAIL' }} else {{ 'OK' }})) -Encoding ASCII\r\n",
            ps_escape(&res_path.to_string_lossy())
        ));
        script.push_str("Start-Sleep -Seconds 2\r\n");

        fs::write(&ps1_path, script)
            .map_err(|e| format!("Failed to write elevated script: {e}"))?;

        let verb = wide("runas");
        let file = wide("powershell.exe");
        let params = wide(&format!(
            "-NoProfile -ExecutionPolicy Bypass -File \"{}\"",
            ps1_path.display()
        ));

        let ret = unsafe {
            ShellExecuteW(
                0,
                verb.as_ptr(),
                file.as_ptr(),
                params.as_ptr(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if ret <= 32 {
            let _ = fs::remove_file(&ps1_path);
            return Err(format!("UAC prompt cancelled or ShellExecuteW failed (code {ret})."));
        }

        // Poll up to 15 minutes for the elevated script to finish
        let start = Instant::now();
        let timeout = Duration::from_secs(900);
        while !res_path.exists() && start.elapsed() < timeout {
            thread::sleep(Duration::from_millis(500));
        }

        if let Ok(transcript) = fs::read_to_string(&log_path) {
            for line in transcript.lines() {
                let t = line.trim();
                if !t.is_empty() && !t.starts_with("****") {
                    log(&format!("[UAC] {t}"));
                }
            }
        }

        let result = fs::read_to_string(&res_path).unwrap_or_default();
        let _ = fs::remove_file(&ps1_path);
        let _ = fs::remove_file(&res_path);
        let _ = fs::remove_file(&log_path);

        if result.trim() == "OK" {
            Ok(true)
        } else if result.trim() == "FAIL" {
            Ok(false)
        } else {
            Err("Timed out waiting for elevated window to finish.".to_string())
        }
    }

    #[cfg(not(windows))]
    {
        let _ = (commands, log);
        Err("Elevated execution is only supported on Windows.".to_string())
    }
}

pub fn open_shell_path(path: &std::path::Path) {
    #[cfg(windows)]
    {
        let _ = Command::new("cmd.exe")
            .args(["/C", "start", "", &path.to_string_lossy()])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
}

pub fn open_data_folder() {
    let dir = data_dir();
    let _ = fs::create_dir_all(&dir);
    open_shell_path(&dir);
}
