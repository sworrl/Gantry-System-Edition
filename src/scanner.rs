use crate::model::{
    classify_winget_item, AppState, CatalogEntry, Category, CustomKind, CustomProgram, ManagedItem,
    Provider, ScanReport,
};
use crate::startup::CREATE_NO_WINDOW;
use chrono::Utc;
use serde_json::Value;
use std::collections::HashMap;
use std::process::Command;
use std::time::Instant;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WingetRow {
    pub name: String,
    pub id: String,
    pub version: String,
    pub available: String,
    pub source: String,
    pub extra: String,
    pub explicit_target_only: bool,
}

fn hidden_cmd(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(std::process::Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

fn run_capture(program: &str, args: &[&str]) -> Result<String, String> {
    let out = hidden_cmd(program)
        .args(args)
        .output()
        .map_err(|e| format!("{program} failed to launch: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if stdout.trim().is_empty() && !out.status.success() {
        return Err(if stderr.trim().is_empty() {
            format!("{program} exited with {}", out.status)
        } else {
            stderr.trim().to_string()
        });
    }
    Ok(stdout)
}

fn clean_winget_lines(raw: &str) -> Vec<String> {
    raw.split('\n')
        .map(|raw_line| {
            let trimmed_nl = raw_line.trim_end_matches('\r');
            // Strip spinner redraws separated by '\r'
            if let Some(idx) = trimmed_nl.rfind('\r') {
                let tail = &trimmed_nl[idx + 1..];
                if !tail.trim().is_empty() {
                    return tail.to_string();
                }
            }
            trimmed_nl.to_string()
        })
        .map(|l| l.trim_start_matches('\u{feff}').to_string())
        .collect()
}

fn is_dashed_separator(line: &str) -> bool {
    let t = line.trim();
    t.len() >= 20 && t.chars().all(|c| c == '-')
}

fn find_col_start(header: &str, name: &str) -> Option<usize> {
    // Word-boundary-safe character offset search
    let h_chars: Vec<char> = header.chars().collect();
    let n_chars: Vec<char> = name.chars().collect();
    if n_chars.is_empty() || n_chars.len() > h_chars.len() {
        return None;
    }
    for i in 0..=h_chars.len() - n_chars.len() {
        let mut ok = true;
        for j in 0..n_chars.len() {
            if !h_chars[i + j].eq_ignore_ascii_case(&n_chars[j]) {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        let left_ok = i == 0 || h_chars[i - 1].is_whitespace();
        let right_idx = i + n_chars.len();
        let right_ok = right_idx == h_chars.len() || h_chars[right_idx].is_whitespace();
        if left_ok && right_ok {
            return Some(i);
        }
    }
    None
}

fn slice_chars(chars: &[char], start: usize, end: Option<usize>) -> String {
    if start >= chars.len() {
        return String::new();
    }
    let e = end.unwrap_or(chars.len()).min(chars.len());
    if e <= start {
        return String::new();
    }
    chars[start..e].iter().collect::<String>().trim().to_string()
}

fn is_summary_line(trimmed: &str) -> bool {
    if trimmed.is_empty() {
        return true;
    }
    let low = trimmed.to_ascii_lowercase();
    if low.ends_with("upgrades available.")
        || low.ends_with("upgrade available.")
        || low.contains("package(s) have pins")
        || low.contains("package(s) have version numbers")
        || low.contains("no installed package found")
        || low.contains("no available upgrade found")
        || low.contains("require explicit targeting")
    {
        return true;
    }
    false
}

/// Parses one or more fixed-width winget CLI tables (`list`, `upgrade`, `search`).
pub fn parse_winget_table(raw: &str) -> Vec<WingetRow> {
    let lines = clean_winget_lines(raw);
    let mut rows = Vec::new();
    let mut i = 0;
    let mut explicit_section = false;

    while i + 1 < lines.len() {
        let line = &lines[i];
        let low = line.to_ascii_lowercase();
        if low.contains("require explicit targeting") {
            explicit_section = true;
            i += 1;
            continue;
        }

        let next = &lines[i + 1];
        if !is_dashed_separator(next) {
            i += 1;
            continue;
        }

        let name_col = find_col_start(line, "Name").unwrap_or(0);
        let Some(id_col) = find_col_start(line, "Id") else {
            i += 2;
            continue;
        };
        let Some(ver_col) = find_col_start(line, "Version") else {
            i += 2;
            continue;
        };
        let avail_col = find_col_start(line, "Available");
        let match_col = find_col_start(line, "Match");
        let src_col = find_col_start(line, "Source");

        // Ordered column list for slicing
        let mut cols: Vec<(&str, usize)> = vec![("name", name_col), ("id", id_col), ("ver", ver_col)];
        if let Some(c) = avail_col {
            cols.push(("avail", c));
        }
        if let Some(c) = match_col {
            cols.push(("match", c));
        }
        if let Some(c) = src_col {
            cols.push(("src", c));
        }
        cols.sort_by_key(|(_, pos)| *pos);

        i += 2; // Skip header + dashed line
        while i < lines.len() {
            let row_line = &lines[i];
            let trimmed = row_line.trim();
            if is_summary_line(trimmed) {
                if trimmed.to_ascii_lowercase().contains("require explicit targeting") {
                    explicit_section = true;
                }
                i += 1;
                break;
            }
            if is_dashed_separator(trimmed) {
                i += 1;
                break;
            }

            let chars: Vec<char> = row_line.chars().collect();
            let mut name = String::new();
            let mut id = String::new();
            let mut version = String::new();
            let mut available = String::new();
            let mut source = String::new();
            let mut extra = String::new();

            for idx in 0..cols.len() {
                let (key, start) = cols[idx];
                let end = cols.get(idx + 1).map(|(_, s)| *s);
                let val = slice_chars(&chars, start, end);
                match key {
                    "name" => name = val,
                    "id" => id = val,
                    "ver" => version = val,
                    "avail" => available = val,
                    "match" => extra = val,
                    "src" => source = val,
                    _ => {}
                }
            }

            // Guard against truncated/garbage rows where Id is empty or spaces only
            if !name.is_empty() && !id.is_empty() {
                // Handle occasional winget overflow where name spills 1 char without space
                if version.starts_with('<') && version.len() > 2 && version.contains(' ') {
                    // keep as-is
                }
                rows.push(WingetRow {
                    name,
                    id,
                    version,
                    available,
                    source,
                    extra,
                    explicit_target_only: explicit_section,
                });
            }
            i += 1;
        }
    }

    rows
}

fn probe_rustup() -> Option<ManagedItem> {
    let toolchains = run_capture("rustup", &["toolchain", "list"]).ok()?;
    let active_tc = toolchains
        .lines()
        .find(|l| l.contains("(default)"))
        .or_else(|| toolchains.lines().next())
        .map(|l| l.replace("(default)", "").trim().to_string())
        .unwrap_or_else(|| "unknown".to_string());

    let rustc_ver = run_capture("rustc", &["--version"])
        .ok()
        .and_then(|s| s.split_whitespace().nth(1).map(|v| v.to_string()))
        .unwrap_or_else(|| active_tc.clone());

    let check_out = run_capture("rustup", &["check"]).unwrap_or_default();
    let mut has_update = false;
    let mut avail: Option<String> = None;
    let mut details_parts = vec![format!("toolchain: {active_tc}")];

    for line in check_out.lines() {
        let low = line.to_ascii_lowercase();
        if low.contains("update available") {
            has_update = true;
            if let Some(arrow_idx) = line.find("->") {
                let target = line[arrow_idx + 2..].trim();
                let ver_tok = target
                    .split_whitespace()
                    .next()
                    .unwrap_or(target)
                    .trim_matches(|c| c == '(' || c == ')');
                if !ver_tok.is_empty() && avail.is_none() {
                    avail = Some(ver_tok.to_string());
                }
            }
            details_parts.push(line.trim().to_string());
        } else if low.contains("up to date") && !details_parts.iter().any(|p| p.contains("Up to date")) {
            details_parts.push(line.trim().to_string());
        }
    }

    Some(ManagedItem {
        key: "dev:rustup".to_string(),
        id: "rustup".to_string(),
        name: "Rust Toolchain (rustup)".to_string(),
        provider: Provider::Rustup,
        category: Category::DevPlatform,
        installed_version: rustc_ver,
        available_version: avail,
        has_update,
        explicit_target_only: false,
        needs_elevation: false,
        source: "rustup".to_string(),
        details: details_parts.join(" | "),
        update_command: Some("rustup self update && rustup update".to_string()),
        download_url: None,
        winget_id: None,
    })
}

fn probe_dotnet() -> Option<ManagedItem> {
    let sdks_raw = run_capture("dotnet", &["--list-sdks"]).ok()?;
    let sdk_versions: Vec<String> = sdks_raw
        .lines()
        .filter_map(|l| l.split_whitespace().next().map(|s| s.to_string()))
        .collect();
    if sdk_versions.is_empty() {
        return None;
    }
    let latest_sdk = sdk_versions.last().cloned().unwrap_or_default();
    let runtimes_count = run_capture("dotnet", &["--list-runtimes"])
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0);

    Some(ManagedItem {
        key: "dev:dotnet".to_string(),
        id: "dotnet-sdks".to_string(),
        name: ".NET SDKs & Runtimes".to_string(),
        provider: Provider::DotNet,
        category: Category::DevPlatform,
        installed_version: latest_sdk,
        available_version: None,
        has_update: false,
        explicit_target_only: false,
        needs_elevation: true,
        source: "dotnet".to_string(),
        details: format!("SDKs: {} ({} runtimes)", sdk_versions.join(", "), runtimes_count),
        update_command: Some("winget upgrade --id Microsoft.DotNet.SDK.10 --exact".to_string()),
        download_url: None,
        winget_id: None,
    })
}

fn probe_pwsh() -> Option<ManagedItem> {
    let out = run_capture("pwsh", &["--version"]).ok()?;
    let ver = out
        .trim()
        .trim_start_matches("PowerShell")
        .trim()
        .to_string();
    if ver.is_empty() {
        return None;
    }
    Some(ManagedItem {
        key: "dev:pwsh".to_string(),
        id: "Microsoft.PowerShell".to_string(),
        name: "PowerShell 7".to_string(),
        provider: Provider::PowerShell,
        category: Category::DevPlatform,
        installed_version: ver,
        available_version: None,
        has_update: false,
        explicit_target_only: false,
        needs_elevation: true,
        source: "winget".to_string(),
        details: "Cross-platform PowerShell runtime".to_string(),
        update_command: Some("winget upgrade --id Microsoft.PowerShell --exact".to_string()),
        download_url: None,
        winget_id: Some("Microsoft.PowerShell".to_string()),
    })
}

fn probe_python(include_pip_global: bool) -> Option<ManagedItem> {
    let mut versions = Vec::new();
    if let Ok(list_out) = run_capture("py", &["--list"]) {
        for line in list_out.lines() {
            let t = line.trim();
            if t.starts_with('-') {
                versions.push(t.to_string());
            }
        }
    }
    let default_ver = run_capture("python", &["--version"])
        .ok()
        .map(|s| s.trim().trim_start_matches("Python").trim().to_string())
        .unwrap_or_else(|| "unknown".to_string());
    if default_ver == "unknown" && versions.is_empty() {
        return None;
    }

    let mut details = if versions.is_empty() {
        format!("default: {default_ver}")
    } else {
        format!("installed: {}", versions.join(" | "))
    };

    let mut has_update = false;
    let mut avail = None;
    if include_pip_global {
        // Strictly target the base interpreter (`-m pip`) and never touch project `.venv` directories
        if let Ok(pip_json) = run_capture("python", &["-m", "pip", "list", "--outdated", "--format=json"]) {
            if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&pip_json) {
                if !arr.is_empty() {
                    has_update = true;
                    avail = Some(format!("{} pip pkgs", arr.len()));
                    let sample: Vec<String> = arr
                        .iter()
                        .take(5)
                        .filter_map(|v| v.get("name").and_then(|n| n.as_str()).map(|s| s.to_string()))
                        .collect();
                    details.push_str(&format!(" | outdated global pip: {}", sample.join(", ")));
                } else {
                    details.push_str(" | global pip up to date");
                }
            }
        }
    } else {
        details.push_str(" | global pip check off (venvs untouched)");
    }

    Some(ManagedItem {
        key: "dev:python".to_string(),
        id: "python".to_string(),
        name: "Python (system & launcher)".to_string(),
        provider: Provider::Python,
        category: Category::DevPlatform,
        installed_version: default_ver,
        available_version: avail,
        has_update,
        explicit_target_only: false,
        needs_elevation: false,
        source: "python".to_string(),
        details,
        update_command: Some("python -m pip list --outdated".to_string()),
        download_url: None,
        winget_id: None,
    })
}

fn probe_node_npm(include_npm_global: bool) -> Option<ManagedItem> {
    let node_ver = run_capture("node", &["--version"])
        .ok()
        .map(|s| s.trim().trim_start_matches('v').to_string())?;
    let npm_cmd = if cfg!(windows) { "npm.cmd" } else { "npm" };
    let npm_ver = run_capture(npm_cmd, &["--version"])
        .ok()
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "?".to_string());

    let mut details = format!("npm {npm_ver}");
    let mut has_update = false;
    let mut avail = None;

    if include_npm_global {
        if let Ok(out) = run_capture(npm_cmd, &["outdated", "-g", "--json"]) {
            let trimmed = out.trim();
            if !trimmed.is_empty() {
                if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) {
                    if !map.is_empty() {
                        has_update = true;
                        avail = Some(format!("{} npm pkgs", map.len()));
                        let names: Vec<String> = map.keys().take(5).cloned().collect();
                        details.push_str(&format!(" | outdated global: {}", names.join(", ")));
                    } else {
                        details.push_str(" | global npm up to date");
                    }
                }
            }
        }
    }

    Some(ManagedItem {
        key: "dev:node".to_string(),
        id: "OpenJS.NodeJS".to_string(),
        name: "Node.js & npm (global)".to_string(),
        provider: Provider::NodeNpm,
        category: Category::DevPlatform,
        installed_version: node_ver,
        available_version: avail,
        has_update,
        explicit_target_only: false,
        needs_elevation: false,
        source: "npm".to_string(),
        details,
        update_command: Some("npm update -g".to_string()),
        download_url: None,
        winget_id: Some("OpenJS.NodeJS.LTS".to_string()),
    })
}

fn probe_go() -> Option<ManagedItem> {
    let out = run_capture("go", &["version"]).ok()?;
    let ver = out
        .split_whitespace()
        .find(|tok| tok.starts_with("go1.") || tok.starts_with("go2."))
        .map(|tok| tok.trim_start_matches("go").to_string())
        .unwrap_or_else(|| out.trim().to_string());
    Some(ManagedItem {
        key: "dev:go".to_string(),
        id: "GoLang.Go".to_string(),
        name: "Go Toolchain".to_string(),
        provider: Provider::GoLang,
        category: Category::DevPlatform,
        installed_version: ver,
        available_version: None,
        has_update: false,
        explicit_target_only: false,
        needs_elevation: true,
        source: "go".to_string(),
        details: out.trim().to_string(),
        update_command: Some("winget upgrade --id GoLang.Go --exact".to_string()),
        download_url: None,
        winget_id: Some("GoLang.Go".to_string()),
    })
}

fn probe_git() -> Option<ManagedItem> {
    let out = run_capture("git", &["--version"]).ok()?;
    let ver = out
        .trim()
        .trim_start_matches("git version")
        .trim()
        .to_string();
    Some(ManagedItem {
        key: "dev:git".to_string(),
        id: "Git.Git".to_string(),
        name: "Git for Windows".to_string(),
        provider: Provider::Git,
        category: Category::DevPlatform,
        installed_version: ver,
        available_version: None,
        has_update: false,
        explicit_target_only: false,
        needs_elevation: true,
        source: "git".to_string(),
        details: out.trim().to_string(),
        update_command: Some("winget upgrade --id Git.Git --exact".to_string()),
        download_url: None,
        winget_id: Some("Git.Git".to_string()),
    })
}

fn probe_gh() -> Option<ManagedItem> {
    let out = run_capture("gh", &["--version"]).ok()?;
    let first = out.lines().next().unwrap_or("").trim();
    let ver = first
        .split_whitespace()
        .nth(2)
        .unwrap_or(first)
        .to_string();
    Some(ManagedItem {
        key: "dev:gh".to_string(),
        id: "GitHub.cli".to_string(),
        name: "GitHub CLI (gh)".to_string(),
        provider: Provider::GitHubCli,
        category: Category::DevPlatform,
        installed_version: ver,
        available_version: None,
        has_update: false,
        explicit_target_only: false,
        needs_elevation: false,
        source: "gh".to_string(),
        details: first.to_string(),
        update_command: Some("winget upgrade --id GitHub.cli --exact".to_string()),
        download_url: None,
        winget_id: Some("GitHub.cli".to_string()),
    })
}

fn probe_wsl() -> Option<ManagedItem> {
    let raw = hidden_cmd("wsl").args(["--version"]).output().ok()?;
    // `wsl --version` outputs UTF-16LE on Windows
    let text = if raw.stdout.len() >= 2 && raw.stdout[1] == 0 {
        let u16s: Vec<u16> = raw
            .stdout
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(&raw.stdout).to_string()
    };
    let ver_line = text
        .lines()
        .find(|l| l.to_ascii_lowercase().contains("wsl version"))
        .or_else(|| text.lines().next())
        .unwrap_or("")
        .trim();
    let ver = ver_line
        .split(':')
        .nth(1)
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| ver_line.to_string());
    if ver.is_empty() {
        return None;
    }
    Some(ManagedItem {
        key: "dev:wsl".to_string(),
        id: "Microsoft.WSL".to_string(),
        name: "Windows Subsystem for Linux (WSL)".to_string(),
        provider: Provider::Wsl,
        category: Category::DevPlatform,
        installed_version: ver,
        available_version: None,
        has_update: false,
        explicit_target_only: false,
        needs_elevation: true,
        source: "wsl".to_string(),
        details: "Requires admin UAC for wsl --update".to_string(),
        update_command: Some("wsl --update".to_string()),
        download_url: None,
        winget_id: Some("Microsoft.WSL".to_string()),
    })
}

fn normalize_ver(v: &str) -> String {
    v.trim().trim_start_matches(['v', 'V']).to_ascii_lowercase()
}

fn fetch_json_curl(url: &str) -> Result<Value, String> {
    let out = hidden_cmd("curl.exe")
        .args([
            "-fsSL",
            "--max-time",
            "12",
            "-H",
            "User-Agent: Gantry-System-Edition/1.0",
            url,
        ])
        .output()
        .map_err(|e| format!("curl.exe failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "HTTP fetch failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    serde_json::from_slice::<Value>(&out.stdout).map_err(|e| format!("Invalid JSON: {e}"))
}

fn probe_custom_program(cp: &CustomProgram) -> ManagedItem {
    match &cp.kind {
        CustomKind::GitHubRepo {
            repo,
            asset_filter,
            installed_version,
        } => {
            let api_url = format!("https://api.github.com/repos/{}/releases/latest", repo.trim());
            let mut avail = None;
            let mut has_update = false;
            let mut download_url = None;
            let mut details = format!("github:{repo}");
            match fetch_json_curl(&api_url) {
                Ok(val) => {
                    if let Some(tag) = val.get("tag_name").and_then(|t| t.as_str()) {
                        if !installed_version.trim().is_empty()
                            && normalize_ver(tag) != normalize_ver(installed_version)
                        {
                            has_update = true;
                            avail = Some(tag.to_string());
                        }
                        details = format!("repo: {repo} | latest: {tag}");
                    }
                    if let Some(assets) = val.get("assets").and_then(|a| a.as_array()) {
                        let filt = asset_filter.trim().to_ascii_lowercase();
                        for a in assets {
                            let aname = a
                                .get("name")
                                .and_then(|n| n.as_str())
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            if filt.is_empty() || aname.contains(&filt) {
                                if let Some(u) = a.get("browser_download_url").and_then(|u| u.as_str()) {
                                    download_url = Some(u.to_string());
                                    break;
                                }
                            }
                        }
                    }
                    if download_url.is_none() {
                        download_url = val
                            .get("html_url")
                            .and_then(|u| u.as_str())
                            .map(|s| s.to_string());
                    }
                }
                Err(e) => {
                    details = format!("repo: {repo} | check error: {e}");
                }
            }

            ManagedItem {
                key: format!("custom:{}", cp.id),
                id: cp.id.clone(),
                name: cp.name.clone(),
                provider: Provider::GitHubRelease,
                category: cp.category,
                installed_version: if installed_version.is_empty() {
                    "untracked".to_string()
                } else {
                    installed_version.clone()
                },
                available_version: avail,
                has_update,
                explicit_target_only: false,
                needs_elevation: false,
                source: "github".to_string(),
                details,
                update_command: None,
                download_url,
                winget_id: None,
            }
        }
        CustomKind::GantryFeed {
            feed_url,
            installed_version,
        } => {
            let mut avail = None;
            let mut has_update = false;
            let mut download_url = None;
            let mut details = format!("feed: {feed_url}");
            match fetch_json_curl(feed_url) {
                Ok(val) => {
                    let latest = val
                        .get("latest")
                        .or_else(|| val.get("version"))
                        .and_then(|v| v.as_str());
                    if let Some(tag) = latest {
                        if !installed_version.trim().is_empty()
                            && normalize_ver(tag) != normalize_ver(installed_version)
                        {
                            has_update = true;
                            avail = Some(tag.to_string());
                        }
                        details = format!("feed latest: {tag} | {feed_url}");
                    }
                    download_url = val
                        .get("download_url")
                        .or_else(|| val.get("url"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                }
                Err(e) => {
                    details = format!("feed error: {e}");
                }
            }
            ManagedItem {
                key: format!("custom:{}", cp.id),
                id: cp.id.clone(),
                name: cp.name.clone(),
                provider: Provider::GantryFeed,
                category: Category::GantrySuite,
                installed_version: if installed_version.is_empty() {
                    "untracked".to_string()
                } else {
                    installed_version.clone()
                },
                available_version: avail,
                has_update,
                explicit_target_only: false,
                needs_elevation: false,
                source: "gantry-feed".to_string(),
                details,
                update_command: None,
                download_url,
                winget_id: None,
            }
        }
        CustomKind::ShellCommand {
            check_cmd,
            update_cmd,
            run_as_admin,
        } => {
            let installed_ver = if check_cmd.trim().is_empty() {
                "custom".to_string()
            } else {
                run_capture("cmd.exe", &["/C", check_cmd])
                    .ok()
                    .and_then(|s| s.lines().next().map(|l| l.trim().to_string()))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "unknown".to_string())
            };
            ManagedItem {
                key: format!("custom:{}", cp.id),
                id: cp.id.clone(),
                name: cp.name.clone(),
                provider: Provider::CustomCommand,
                category: cp.category,
                installed_version: installed_ver,
                available_version: None,
                has_update: false,
                explicit_target_only: false,
                needs_elevation: *run_as_admin,
                source: "custom".to_string(),
                details: format!("cmd: {update_cmd}"),
                update_command: Some(update_cmd.clone()),
                download_url: None,
                winget_id: None,
            }
        }
    }
}

pub fn scan_all_providers(state: &AppState) -> ScanReport {
    let start = Instant::now();
    let mut warnings = Vec::new();
    let include_pip = state.include_pip_global;
    let include_npm = state.include_npm_global;
    let custom_list = state.custom_programs.clone();

    let (
        winget_list_res,
        winget_upg_res,
        rustup_item,
        dotnet_item,
        pwsh_item,
        python_item,
        node_item,
        go_item,
        git_item,
        gh_item,
        wsl_item,
        custom_items,
    ) = std::thread::scope(|s| {
        let h_list = s.spawn(|| {
            run_capture(
                "winget",
                &["list", "--accept-source-agreements", "--disable-interactivity"],
            )
        });
        let h_upg = s.spawn(|| {
            run_capture(
                "winget",
                &[
                    "upgrade",
                    "--include-unknown",
                    "--accept-source-agreements",
                    "--disable-interactivity",
                ],
            )
        });
        let h_rust = s.spawn(probe_rustup);
        let h_dotnet = s.spawn(probe_dotnet);
        let h_pwsh = s.spawn(probe_pwsh);
        let h_py = s.spawn(|| probe_python(include_pip));
        let h_node = s.spawn(|| probe_node_npm(include_npm));
        let h_go = s.spawn(probe_go);
        let h_git = s.spawn(probe_git);
        let h_gh = s.spawn(probe_gh);
        let h_wsl = s.spawn(probe_wsl);
        let h_custom = s.spawn(|| {
            custom_list
                .iter()
                .map(probe_custom_program)
                .collect::<Vec<_>>()
        });

        (
            h_list.join().unwrap_or_else(|_| Err("winget list panicked".into())),
            h_upg.join().unwrap_or_else(|_| Err("winget upgrade panicked".into())),
            h_rust.join().unwrap_or(None),
            h_dotnet.join().unwrap_or(None),
            h_pwsh.join().unwrap_or(None),
            h_py.join().unwrap_or(None),
            h_node.join().unwrap_or(None),
            h_go.join().unwrap_or(None),
            h_git.join().unwrap_or(None),
            h_gh.join().unwrap_or(None),
            h_wsl.join().unwrap_or(None),
            h_custom.join().unwrap_or_default(),
        )
    });

    let mut items_by_key: HashMap<String, ManagedItem> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut winget_updates_map: HashMap<String, WingetRow> = HashMap::new();

    match winget_upg_res {
        Ok(raw) => {
            for row in parse_winget_table(&raw) {
                winget_updates_map.insert(row.id.to_ascii_lowercase(), row);
            }
        }
        Err(e) => warnings.push(format!("winget upgrade check: {e}")),
    }

    match winget_list_res {
        Ok(raw) => {
            for row in parse_winget_table(&raw) {
                let (provider, category, needs_elevation) =
                    classify_winget_item(&row.id, &row.name, &row.source);
                let key = format!("{}:{}", provider.label(), row.id);
                let id_low = row.id.to_ascii_lowercase();
                let mut available_version = if row.available.is_empty() {
                    None
                } else {
                    Some(row.available.clone())
                };
                let mut has_update = available_version.is_some();
                let mut explicit_target_only = row.explicit_target_only;

                if let Some(upg) = winget_updates_map.remove(&id_low) {
                    if !upg.available.is_empty() {
                        available_version = Some(upg.available);
                        has_update = true;
                    }
                    if upg.explicit_target_only {
                        explicit_target_only = true;
                    }
                }

                let src = if row.source.is_empty() {
                    provider.label().to_string()
                } else {
                    row.source.clone()
                };

                let item = ManagedItem {
                    key: key.clone(),
                    id: row.id.clone(),
                    name: row.name,
                    provider,
                    category,
                    installed_version: if row.version.is_empty() {
                        "Unknown".to_string()
                    } else {
                        row.version
                    },
                    available_version,
                    has_update,
                    explicit_target_only,
                    needs_elevation,
                    source: src,
                    details: if explicit_target_only {
                        "Requires explicit package target".to_string()
                    } else {
                        String::new()
                    },
                    update_command: if provider.is_winget_managed() {
                        Some(format!("winget upgrade --id {} --exact", row.id))
                    } else {
                        None
                    },
                    download_url: None,
                    winget_id: if provider.is_winget_managed() {
                        Some(row.id)
                    } else {
                        None
                    },
                };

                if !items_by_key.contains_key(&key) {
                    order.push(key.clone());
                }
                items_by_key.insert(key, item);
            }
        }
        Err(e) => warnings.push(format!("winget list: {e}")),
    }

    // Add any upgrade rows that weren't returned by `winget list`
    for (_, upg) in winget_updates_map {
        let (provider, category, needs_elevation) =
            classify_winget_item(&upg.id, &upg.name, &upg.source);
        let key = format!("{}:{}", provider.label(), upg.id);
        let has_update = !upg.available.is_empty();
        let item = ManagedItem {
            key: key.clone(),
            id: upg.id.clone(),
            name: upg.name,
            provider,
            category,
            installed_version: if upg.version.is_empty() {
                "Unknown".to_string()
            } else {
                upg.version
            },
            available_version: if has_update {
                Some(upg.available)
            } else {
                None
            },
            has_update,
            explicit_target_only: upg.explicit_target_only,
            needs_elevation,
            source: if upg.source.is_empty() {
                provider.label().to_string()
            } else {
                upg.source
            },
            details: if upg.explicit_target_only {
                "Requires explicit package target".to_string()
            } else {
                String::new()
            },
            update_command: Some(format!("winget upgrade --id {} --exact", upg.id)),
            download_url: None,
            winget_id: Some(upg.id),
        };
        if !items_by_key.contains_key(&key) {
            order.push(key.clone());
        }
        items_by_key.insert(key, item);
    }

    // Cross-link winget update status onto dev platform summary cards without double-counting
    let mut linked_winget_updates: HashMap<String, Option<String>> = HashMap::new();
    for item in items_by_key.values() {
        if item.has_update {
            linked_winget_updates.insert(item.id.to_ascii_lowercase(), item.available_version.clone());
        }
    }

    let dev_cards = [
        rustup_item,
        dotnet_item,
        pwsh_item,
        python_item,
        node_item,
        go_item,
        git_item,
        gh_item,
        wsl_item,
    ];
    let mut dev_items_out = Vec::new();
    for maybe_dev in dev_cards {
        if let Some(mut d) = maybe_dev {
            if let Some(wid) = &d.winget_id {
                if let Some(avail) = linked_winget_updates.get(&wid.to_ascii_lowercase()) {
                    d.details = format!(
                        "{} | winget update: {}",
                        d.details,
                        avail.as_deref().unwrap_or("available")
                    );
                    // Keep `has_update` false on the summary card if the winget row already counts it
                    // so `Updates (N)` does not double-count the same package.
                    if d.available_version.is_none() {
                        d.available_version = avail.clone();
                    }
                }
            }
            dev_items_out.push(d);
        }
    }

    let mut items: Vec<ManagedItem> = Vec::with_capacity(dev_items_out.len() + order.len() + custom_items.len());
    items.extend(dev_items_out);
    items.extend(custom_items);
    for k in order {
        if let Some(it) = items_by_key.remove(&k) {
            items.push(it);
        }
    }

    let updates_available = items
        .iter()
        .filter(|i| i.has_update && !state.is_ignored(&i.key))
        .count();
    let dev_platforms_count = items
        .iter()
        .filter(|i| i.category == Category::DevPlatform)
        .count();

    ScanReport {
        scanned_at_utc: Utc::now().to_rfc3339(),
        duration_ms: start.elapsed().as_millis() as u64,
        total_items: items.len(),
        updates_available,
        dev_platforms_count,
        items,
        warnings,
    }
}

pub fn search_winget_catalog(query: &str) -> Result<Vec<CatalogEntry>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let raw = run_capture(
        "winget",
        &[
            "search",
            q,
            "--accept-source-agreements",
            "--disable-interactivity",
        ],
    )?;
    let rows = parse_winget_table(&raw);
    Ok(rows
        .into_iter()
        .take(80)
        .map(|r| CatalogEntry {
            name: r.name,
            id: r.id,
            version: r.version,
            source: r.source,
            extra: r.extra,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_real_winget_upgrade_with_spinners() {
        let sample = "\
   - \r   \\ \rName                        Id                              Version       Available     Source\r\n\
----------------------------------------------------------------------------------------------\r\n\
CPUID CPU-Z 3.01            CPUID.CPU-Z                     3.01          3.02.1        winget\r\n\
QGIS 3.44.15 'Solothurn'    OSGeo.QGIS_LTR                  3.44.15       3.44.16       winget\r\n\
Windows Subsystem for Linux Microsoft.WSL                   2.7.12.0      3.0.5         winget\r\n\
3 upgrades available.\r\n\
\r\n\
The following packages have an upgrade available, but require explicit targeting for upgrade:\r\n\
Name          Id                 Version Available Source\r\n\
---------------------------------------------------------\r\n\
Example Tool  Vendor.ExampleTool 1.0.0   2.0.0     winget\r\n\
1 upgrade available.\r\n";

        let rows = parse_winget_table(sample);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].id, "CPUID.CPU-Z");
        assert_eq!(rows[0].version, "3.01");
        assert_eq!(rows[0].available, "3.02.1");
        assert_eq!(rows[0].source, "winget");
        assert!(!rows[0].explicit_target_only);

        assert_eq!(rows[2].id, "Microsoft.WSL");
        assert_eq!(rows[2].available, "3.0.5");

        assert_eq!(rows[3].id, "Vendor.ExampleTool");
        assert!(rows[3].explicit_target_only);
    }

    #[test]
    fn parse_winget_list_with_empty_source() {
        let sample = "\
Name                  Id                                    Version   Available Source\r\n\
--------------------------------------------------------------------------------------\r\n\
Baldur's Gate 3       ARP\\Machine\\X64\\Steam App 1086940     Unknown             \r\n\
Antigravity 2.43.1    Google.Antigravity                    2.43.1              winget\r\n";

        let rows = parse_winget_table(sample);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "ARP\\Machine\\X64\\Steam App 1086940");
        assert_eq!(rows[0].source, "");
        assert_eq!(rows[1].id, "Google.Antigravity");
        assert_eq!(rows[1].source, "winget");
    }
}
