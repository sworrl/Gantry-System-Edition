# Gantry: System Edition

<img src="assets/gantry-system-256.png" alt="Gantry: System Edition Icon" width="88" height="88">

Windows desktop updater and system tray daemon built in Rust (`egui`/`eframe`) on the same obsidian-dark UI language as [sworrl/Gantry](https://github.com/sworrl/Gantry). It tracks and updates installed 3rd-party Windows apps via `winget`, monitors local developer toolchains directly, searches and installs any package from the `winget` catalog, and tracks custom GitHub Releases, Gantry `releases.json` feeds, or shell update commands.

![Gantry: System Edition live screenshot](docs/media/gantry-system-edition-ui.png)

## What It Tracks

- **3rd-party Windows apps (`winget` / `msstore`)**: Parses `winget list` and `winget upgrade --include-unknown` to inventory installed software, separate unmanaged ARP/MSIX entries from `winget`-managed packages, and queue updates individually or in a batch.
- **Dev platforms and runtimes**: Direct CLI probes for `rustup`, `.NET` SDKs/runtimes, PowerShell 7, Python (`py --list`), Node.js and global `npm`, Go, Git, GitHub CLI (`gh`), and WSL. Project Python virtualenvs are never touched; global `pip` outdated checks are off by default and opt-in in Settings.
- **Catalog / Add**: Live `winget search` with one-click standard or admin install for any Windows program. Unmanaged ARP entries in `All Apps` include a `Find in Catalog` shortcut.
- **Custom programs and feeds**: Add any GitHub repo (`owner/repo`), any Gantry `releases.json` URL, or any shell check/update command (standard or elevated).
- **Single-prompt UAC batching**: Packages requiring administrator privileges (such as `Microsoft.WSL`, VC++ runtimes, or user-triggered `ADMIN` updates) launch through Windows `ShellExecuteW` `runas`. During `Update All`, elevated upgrades are grouped into a single PowerShell UAC prompt instead of prompting once per app.
- **System tray daemon**: Single-instance mutex (`Local\GantrySystemEditionSingleton`), `TaskbarCreated` recovery, dynamic update count tooltip, balloon notifications when scheduled checks find new updates, and optional `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` autostart (`--tray`).

## Tabs

| Tab | Purpose |
| --- | --- |
| `UPDATES (N)` | Pending updates across `winget`, dev toolchains, and custom feeds with `UPDATE`, `ADMIN`, `PIN`, and `IGNORE` controls |
| `DEV PLATFORMS (N)` | Dedicated view for local toolchains (`rustup`, `.NET`, `pwsh`, `python`, `node`/`npm`, `go`, `git`, `gh`, `wsl`) and dev apps |
| `ALL APPS (N)` | Full installed inventory with search and filters (`All`, `Winget`, `Dev & SDKs`, `Store / MSIX`, `Standalone / ARP`, `Pinned`, `Ignored`) |
| `CATALOG / ADD` | Live `winget search` and quick-pick buttons to install any Windows program |
| `CUSTOM (N)` | Add or remove GitHub Release repos, Gantry `releases.json` feeds, or custom shell update commands |
| `LOGS` | Streaming command output with `COPY LOG`, `CLEAR`, and `OPEN DATA FOLDER` |

## Install and Run

### From Release Zip

Download `Gantry-System-Edition-v1.0.0-win64.zip` from [Releases](https://github.com/sworrl/Gantry-System-Edition/releases/latest), extract it, and run:

```powershell
.\scripts\install.ps1
```

Pass `-EnableStartup` to register Windows tray startup or `-Launch` to open the app immediately after install. The binary installs to `%LOCALAPPDATA%\Programs\Gantry-System-Edition\gantry-system-edition.exe` with a Start Menu shortcut (`Gantry System Edition.lnk`).

### Build from Source

Requires Rust stable (`x86_64-pc-windows-gnu` or `msvc`) and `windres` (GNU) or `rc.exe` (MSVC) to embed icons and version info:

```powershell
cargo test
cargo build --release
.\scripts\install.ps1 -Launch
```

## CLI Flags

| Flag | Behavior |
| --- | --- |
| `--tray` | Start hidden in the system tray |
| `--scan-json [path]` | Run a headless scan across all providers and write JSON to stdout or `path` |
| `--check` | Print a plain summary of available updates and exit |
| `--verify-tray` | Test Win32 `Shell_NotifyIconW` tray registration and exit |
| `--version` | Print version string |

## Local State and Logs

User settings, pinned/ignored package keys, custom entries, and logs are stored in `%LOCALAPPDATA%\GantrySystemEdition\`:

- `state.json`: pinned keys, ignored keys, custom programs, check interval, silent/npm/pip toggles
- `gantry-system.log`: scan, tray, and update history

## License

GNU General Public License v3.0 (`GPL-3.0`). See [LICENSE](LICENSE).
