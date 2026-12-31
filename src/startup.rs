use crate::model::{data_dir, APP_NAME};
use chrono::Utc;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
use std::process::Command;

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
const RUN_REG_PATH: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_REG_VALUE: &str = "GantrySystemEdition";

pub fn append_log(line: &str) {
    let dir = data_dir();
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("gantry-system.log");
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let ts = Utc::now().format("%Y-%m-%dT%H:%M:%SZ");
        let _ = writeln!(file, "[{ts}] {line}");
    }
}

pub fn is_windows_startup_enabled() -> bool {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("reg");
        cmd.args(["query", RUN_REG_PATH, "/v", RUN_REG_VALUE]);
        cmd.creation_flags(CREATE_NO_WINDOW);
        if let Ok(out) = cmd.output() {
            return out.status.success();
        }
        false
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn set_windows_startup_enabled(
    enabled: bool,
    exe_override: Option<&Path>,
) -> Result<String, String> {
    #[cfg(windows)]
    {
        if enabled {
            let resolved = exe_override
                .map(|p| p.to_path_buf())
                .or_else(|| std::env::current_exe().ok())
                .ok_or_else(|| "Unable to locate gantry-system-edition.exe".to_string())?;
            let value = format!("\"{}\" --tray", resolved.display());
            let mut cmd = Command::new("reg");
            cmd.args([
                "add",
                RUN_REG_PATH,
                "/v",
                RUN_REG_VALUE,
                "/t",
                "REG_SZ",
                "/d",
                &value,
                "/f",
            ]);
            cmd.creation_flags(CREATE_NO_WINDOW);
            let out = cmd.output().map_err(|e| format!("reg add failed: {e}"))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(if err.is_empty() {
                    format!("reg add exited with {}", out.status)
                } else {
                    err
                });
            }
            append_log(&format!("Windows startup enabled: {value}"));
            Ok(format!("Enabled Windows startup for {APP_NAME}"))
        } else {
            let mut cmd = Command::new("reg");
            cmd.args(["delete", RUN_REG_PATH, "/v", RUN_REG_VALUE, "/f"]);
            cmd.creation_flags(CREATE_NO_WINDOW);
            let _ = cmd.output();
            append_log("Windows startup disabled");
            Ok(format!("Disabled Windows startup for {APP_NAME}"))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (enabled, exe_override);
        Err("Windows startup is only supported on Windows".to_string())
    }
}
