#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

mod model;
mod scanner;
mod startup;
mod toast;
mod tray;
mod ui;
mod updater;

use model::{AppState, APP_NAME, APP_VERSION};
use scanner::scan_all_providers;
use std::fs;
use tray::{acquire_single_instance, verify_tray_registration, SingleInstanceResult};
use ui::{load_viewport_icon, GantrySystemApp};

#[cfg(windows)]
fn attach_parent_console() {
    unsafe {
        let _ = windows_sys::Win32::System::Console::AttachConsole(
            windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has_cli_output = args.iter().any(|a| {
        matches!(
            a.as_str(),
            "--version" | "--scan-json" | "--check" | "--verify-tray" | "--test-toast"
        )
    });

    #[cfg(windows)]
    if has_cli_output {
        attach_parent_console();
    }

    if args.iter().any(|a| a == "--version") {
        println!("{APP_NAME} {APP_VERSION}");
        return;
    }

    if let Some(pos) = args.iter().position(|a| a == "--scan-json") {
        let state = AppState::load();
        let report = scan_all_providers(&state);
        let json = serde_json::to_string_pretty(&report).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"));
        if let Some(out_path) = args.get(pos + 1).filter(|s| !s.starts_with("--")) {
            if let Err(e) = fs::write(out_path, &json) {
                eprintln!("Failed to write {out_path}: {e}");
                std::process::exit(1);
            }
        } else {
            println!("{json}");
        }
        return;
    }

    if args.iter().any(|a| a == "--check") {
        let state = AppState::load();
        let report = scan_all_providers(&state);
        println!(
            "{APP_NAME} {APP_VERSION}: {} items scanned in {} ms, {} updates available, {} dev platform entries.",
            report.total_items, report.duration_ms, report.updates_available, report.dev_platforms_count
        );
        for item in report.items.iter().filter(|i| i.has_update) {
            println!(
                "  [{}] {} ({}) {} -> {}",
                item.provider.label(),
                item.name,
                item.id,
                item.installed_version,
                item.available_version.as_deref().unwrap_or("available")
            );
        }
        return;
    }

    if args.iter().any(|a| a == "--verify-tray") {
        match verify_tray_registration() {
            Ok(info) => {
                println!(
                    "TRAY_VERIFY=OK hwnd=0x{:x} hicon=0x{:x} nim_add_ok={} shell_tray_found={}",
                    info.hwnd, info.hicon, info.nim_add_ok, info.shell_tray_found
                );
                return;
            }
            Err(e) => {
                eprintln!("TRAY_VERIFY=FAIL {e}");
                std::process::exit(1);
            }
        }
    }

    if args.iter().any(|a| a == "--test-toast") {
        let req = toast::ToastRequest::info(
            APP_NAME,
            "Native Windows toast notifications are working.",
        )
        .with_attribution(APP_NAME)
        .with_action("Open", "open")
        .with_tag("test-toast")
        .with_group("gantry-system");
        match toast::send_toast_sync(&req) {
            Ok(()) => {
                println!("TOAST_TEST=OK aumid={}", toast::TOAST_AUMID);
                return;
            }
            Err(e) => {
                eprintln!("TOAST_TEST=FAIL {e}");
                std::process::exit(1);
            }
        }
    }

    let start_in_tray = args.iter().any(|a| a == "--tray");
    let _guard = match acquire_single_instance(!start_in_tray) {
        SingleInstanceResult::Primary(g) => g,
        SingleInstanceResult::AlreadyRunning => return,
    };

    toast::register_process_aumid();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_decorations(false)
        .with_resizable(true)
        .with_inner_size([1120.0, 740.0])
        .with_min_inner_size([920.0, 560.0]);
    if let Some(icon) = load_viewport_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let _ = eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| Ok(Box::new(GantrySystemApp::new(cc, start_in_tray)))),
    );
}
