use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

pub const APP_NAME: &str = "Gantry: System Edition";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DATA_DIR_NAME: &str = "GantrySystemEdition";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Provider {
    Winget,
    MsStore,
    Rustup,
    DotNet,
    PowerShell,
    Python,
    NodeNpm,
    GoLang,
    Git,
    GitHubCli,
    Wsl,
    GantryFeed,
    GitHubRelease,
    CustomCommand,
    UnmanagedArp,
    UnmanagedMsix,
}

impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Provider::Winget => "winget",
            Provider::MsStore => "msstore",
            Provider::Rustup => "rustup",
            Provider::DotNet => "dotnet",
            Provider::PowerShell => "pwsh",
            Provider::Python => "python",
            Provider::NodeNpm => "npm",
            Provider::GoLang => "go",
            Provider::Git => "git",
            Provider::GitHubCli => "gh",
            Provider::Wsl => "wsl",
            Provider::GantryFeed => "gantry-feed",
            Provider::GitHubRelease => "github",
            Provider::CustomCommand => "custom",
            Provider::UnmanagedArp => "arp",
            Provider::UnmanagedMsix => "msix",
        }
    }

    pub fn is_winget_managed(self) -> bool {
        matches!(self, Provider::Winget | Provider::MsStore)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Category {
    ThirdPartyApp,
    DevPlatform,
    SystemRuntime,
    GantrySuite,
    CustomProgram,
    StoreApp,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::ThirdPartyApp => "3rd-Party App",
            Category::DevPlatform => "Dev Platform",
            Category::SystemRuntime => "System Runtime",
            Category::GantrySuite => "Gantry Suite",
            Category::CustomProgram => "Custom",
            Category::StoreApp => "Store / MSIX",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagedItem {
    pub key: String,
    pub id: String,
    pub name: String,
    pub provider: Provider,
    pub category: Category,
    pub installed_version: String,
    pub available_version: Option<String>,
    pub has_update: bool,
    pub explicit_target_only: bool,
    pub needs_elevation: bool,
    pub source: String,
    pub details: String,
    pub update_command: Option<String>,
    pub download_url: Option<String>,
    pub winget_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub name: String,
    pub id: String,
    pub version: String,
    pub source: String,
    pub extra: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum CustomKind {
    GitHubRepo {
        repo: String,
        asset_filter: String,
        installed_version: String,
    },
    GantryFeed {
        feed_url: String,
        installed_version: String,
    },
    ShellCommand {
        check_cmd: String,
        update_cmd: String,
        run_as_admin: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomProgram {
    pub id: String,
    pub name: String,
    pub category: Category,
    pub kind: CustomKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanReport {
    pub scanned_at_utc: String,
    pub duration_ms: u64,
    pub total_items: usize,
    pub updates_available: usize,
    pub dev_platforms_count: usize,
    pub items: Vec<ManagedItem>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    pub pinned_keys: BTreeSet<String>,
    pub ignored_keys: BTreeSet<String>,
    pub custom_programs: Vec<CustomProgram>,
    pub check_interval_minutes: u32,
    pub silent_winget_upgrades: bool,
    pub include_pip_global: bool,
    pub include_npm_global: bool,
    pub minimize_to_tray_on_close: bool,
    pub windows_toasts_enabled: bool,
    pub last_scan_utc: Option<String>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            pinned_keys: BTreeSet::new(),
            ignored_keys: BTreeSet::new(),
            custom_programs: Vec::new(),
            check_interval_minutes: 240,
            silent_winget_upgrades: true,
            include_pip_global: false,
            include_npm_global: true,
            minimize_to_tray_on_close: true,
            windows_toasts_enabled: true,
            last_scan_utc: None,
        }
    }
}

pub fn data_dir() -> PathBuf {
    let base = dirs::data_local_dir().unwrap_or_else(std::env::temp_dir);
    base.join(DATA_DIR_NAME)
}

pub fn state_path() -> PathBuf {
    data_dir().join("state.json")
}

impl AppState {
    pub fn load() -> Self {
        let path = state_path();
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(parsed) = serde_json::from_str::<AppState>(&raw) {
                return parsed;
            }
        }
        Self::default()
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = data_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("Failed to create data dir: {e}"))?;
        let raw = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize state: {e}"))?;
        let path = state_path();
        let tmp = dir.join("state.json.tmp");
        fs::write(&tmp, raw).map_err(|e| format!("Failed to write state tmp: {e}"))?;
        fs::rename(&tmp, &path).map_err(|e| format!("Failed to replace state file: {e}"))?;
        Ok(())
    }

    pub fn is_pinned(&self, key: &str) -> bool {
        self.pinned_keys.contains(key)
    }

    pub fn is_ignored(&self, key: &str) -> bool {
        self.ignored_keys.contains(key)
    }

    pub fn toggle_pin(&mut self, key: &str) {
        if !self.pinned_keys.remove(key) {
            self.pinned_keys.insert(key.to_string());
        }
    }

    pub fn toggle_ignore(&mut self, key: &str) {
        if !self.ignored_keys.remove(key) {
            self.ignored_keys.insert(key.to_string());
        }
    }
}

pub fn classify_winget_item(id: &str, name: &str, source: &str) -> (Provider, Category, bool) {
    let id_low = id.to_ascii_lowercase();
    let name_low = name.to_ascii_lowercase();
    let src_low = source.to_ascii_lowercase();

    if id.starts_with("ARP\\") {
        let is_dev = is_dev_name(&name_low);
        let cat = if is_dev {
            Category::DevPlatform
        } else {
            Category::ThirdPartyApp
        };
        return (Provider::UnmanagedArp, cat, false);
    }

    if id.starts_with("MSIX\\") {
        return (Provider::UnmanagedMsix, Category::StoreApp, false);
    }

    let provider = if src_low == "msstore" {
        Provider::MsStore
    } else {
        Provider::Winget
    };

    if id_low.contains("gantry") || name_low.contains("gantry") || name_low.contains("insider horizon") {
        return (provider, Category::GantrySuite, false);
    }

    let needs_elevation = id_low == "microsoft.wsl"
        || id_low.starts_with("microsoft.vcredist.")
        || id_low == "microsoft.powershell"
        || id_low.starts_with("microsoft.dotnet.sdk.")
        || id_low.starts_with("microsoft.dotnet.runtime.")
        || id_low.starts_with("microsoft.dotnet.desktopruntime.")
        || id_low == "git.git"
        || id_low == "microsoft.gameinput"
        || id_low == "softwarefreedomconservancy.qemu"
        || id_low == "osgeo.qgis_ltr"
        || id_low.starts_with("osgeo.qgis")
        || id_low.starts_with("docker.");

    let dev_prefixes = [
        "microsoft.dotnet.",
        "microsoft.powershell",
        "rustlang.",
        "python.python.",
        "openjs.nodejs",
        "golang.go",
        "git.git",
        "github.",
        "microsoft.wsl",
        "microsoft.visualstudio",
        "docker.",
        "kitware.cmake",
        "llvm.",
        "oracle.jdk",
        "eclipseadoptium.",
        "jetbrains.",
        "google.antigravity",
        "anthropic.",
        "ollama.",
        "softwarefreedomconservancy.qemu",
        "hashicorps.",
        "hashicorp.",
        "kubernetes.",
        "astral-sh.",
        "oven-sh.",
        "jqlang.",
        "burntsushi.",
        "sharkdp.",
        "junegunn.",
        "sqlite.",
        "postgresql.",
        "wiresharkfoundation.",
        "notepad++.notepad++",
        "postman.",
        "insomnia.",
        "dbeaver.",
        "putty.",
        "winscp.",
    ];

    if dev_prefixes.iter().any(|p| id_low.starts_with(p)) || is_dev_name(&name_low) {
        return (provider, Category::DevPlatform, needs_elevation);
    }

    let runtime_prefixes = [
        "microsoft.vcredist.",
        "microsoft.appinstaller",
        "microsoft.directx",
        "microsoft.gameinput",
        "microsoft.edgewebview2",
        "microsoft.windowsappruntime",
        "microsoft.ui.xaml",
        "microsoft.vclibs",
        "microsoft.hevc",
        "microsoft.av1",
        "microsoft.webp",
    ];

    if runtime_prefixes.iter().any(|p| id_low.starts_with(p)) {
        return (provider, Category::SystemRuntime, needs_elevation);
    }

    if provider == Provider::MsStore {
        return (provider, Category::StoreApp, needs_elevation);
    }

    (provider, Category::ThirdPartyApp, needs_elevation)
}

fn is_dev_name(name_low: &str) -> bool {
    let keywords = [
        "visual studio",
        "vs code",
        "windows sdk",
        "mingw",
        "msys2",
        "cmake",
        "ninja",
        "rustup",
        "cargo",
        "node.js",
        "python 3.",
        "powershell 7",
        "git ",
        "github cli",
        "wsl",
        "docker",
        "qemu",
        "sdk",
        "jdk",
        "llvm",
        "clang",
        "android studio",
        "wireshark",
        "antigravity",
        "claude",
        "ollama",
    ];
    keywords.iter().any(|k| name_low.contains(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_dev_and_system_packages() {
        let (p, c, elev) = classify_winget_item("Microsoft.WSL", "Windows Subsystem for Linux", "winget");
        assert_eq!(p, Provider::Winget);
        assert_eq!(c, Category::DevPlatform);
        assert!(elev);

        let (p2, c2, elev2) = classify_winget_item("CPUID.CPU-Z", "CPUID CPU-Z 3.01", "winget");
        assert_eq!(p2, Provider::Winget);
        assert_eq!(c2, Category::ThirdPartyApp);
        assert!(!elev2);

        let (p3, c3, elev3) = classify_winget_item("Microsoft.VCRedist.2015+.x64", "Visual C++ Redist", "winget");
        assert_eq!(p3, Provider::Winget);
        assert_eq!(c3, Category::SystemRuntime);
        assert!(elev3);

        let (p4, c4, _) = classify_winget_item("ARP\\Machine\\X64\\Steam App 1086940", "Baldur's Gate 3", "");
        assert_eq!(p4, Provider::UnmanagedArp);
        assert_eq!(c4, Category::ThirdPartyApp);
    }

    #[test]
    fn toggle_pin_and_ignore() {
        let mut st = AppState::default();
        let k = "winget:CPUID.CPU-Z";
        assert!(!st.is_pinned(k));
        st.toggle_pin(k);
        assert!(st.is_pinned(k));
        st.toggle_pin(k);
        assert!(!st.is_pinned(k));

        st.toggle_ignore(k);
        assert!(st.is_ignored(k));
        st.toggle_ignore(k);
        assert!(!st.is_ignored(k));
    }

    #[test]
    fn app_state_defaults_windows_toasts_enabled() {
        let st: AppState = serde_json::from_str("{}").expect("deserialize empty state");
        assert!(st.windows_toasts_enabled);
    }
}
