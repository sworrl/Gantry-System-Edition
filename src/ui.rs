use crate::model::{
    AppState, CatalogEntry, Category, CustomKind, CustomProgram, ManagedItem, Provider, ScanReport,
    APP_NAME, APP_VERSION,
};
use crate::startup::{is_windows_startup_enabled, set_windows_startup_enabled};
use crate::tray::{start_tray, TrayController, TrayEvent};
use crate::updater::{open_data_folder, spawn_worker, WorkerCmd, WorkerEvent, WorkerHandle};
use egui::{
    Align, Align2, Color32, ColorImage, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect,
    ResizeDirection, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Vec2,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

const ICON_256_PNG: &[u8] = include_bytes!("../assets/gantry-system-256.png");
const ICON_TRAY_PNG: &[u8] = include_bytes!("../assets/gantry-system-tray.png");

const BG_OBSIDIAN: Color32 = Color32::from_rgb(13, 14, 17);
const BG_HEADER: Color32 = Color32::from_rgb(11, 12, 15);
const BG_CARD: Color32 = Color32::from_rgb(18, 19, 24);
const BG_SURFACE: Color32 = Color32::from_rgb(14, 15, 20);
const BG_BUTTON: Color32 = Color32::from_rgb(20, 22, 28);
const BORDER_HAIRLINE: Color32 = Color32::from_rgb(38, 41, 50);
const BORDER_STRONG: Color32 = Color32::from_rgb(56, 61, 74);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(243, 244, 246);
const TEXT_MUTED: Color32 = Color32::from_rgb(139, 144, 157);
const TEXT_DIM: Color32 = Color32::from_rgb(96, 102, 116);

const ACCENT_GOLD: Color32 = Color32::from_rgb(230, 184, 76);
const ACCENT_GOLD_BG: Color32 = Color32::from_rgb(48, 39, 18);
const ACCENT_CYAN: Color32 = Color32::from_rgb(56, 189, 248);
const ACCENT_CYAN_BG: Color32 = Color32::from_rgb(16, 40, 56);
const ACCENT_EMERALD: Color32 = Color32::from_rgb(52, 211, 153);
const ACCENT_EMERALD_BG: Color32 = Color32::from_rgb(14, 42, 32);
const ACCENT_AMBER: Color32 = Color32::from_rgb(245, 158, 11);
const ACCENT_RED: Color32 = Color32::from_rgb(248, 113, 113);

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Updates,
    DevPlatforms,
    AllApps,
    Catalog,
    Custom,
    Logs,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppFilter {
    All,
    Winget,
    DevAndSdks,
    StoreMsix,
    StandaloneArp,
    Pinned,
    Ignored,
}

impl AppFilter {
    fn label(self) -> &'static str {
        match self {
            AppFilter::All => "All",
            AppFilter::Winget => "Winget",
            AppFilter::DevAndSdks => "Dev & SDKs",
            AppFilter::StoreMsix => "Store / MSIX",
            AppFilter::StandaloneArp => "Standalone / ARP",
            AppFilter::Pinned => "Pinned",
            AppFilter::Ignored => "Ignored",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AddCustomMode {
    GitHubRepo,
    GantryFeed,
    ShellCommand,
}

pub fn load_viewport_icon() -> Option<Arc<egui::IconData>> {
    let img = image::load_from_memory(ICON_TRAY_PNG)
        .or_else(|_| image::load_from_memory(ICON_256_PNG))
        .ok()?
        .to_rgba8();
    let (w, h) = img.dimensions();
    Some(Arc::new(egui::IconData {
        rgba: img.into_raw(),
        width: w,
        height: h,
    }))
}

fn load_header_texture(ctx: &egui::Context) -> Option<TextureHandle> {
    let img = image::load_from_memory(ICON_256_PNG).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    let ci = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw());
    Some(ctx.load_texture("gantry_system_logo", ci, TextureOptions::LINEAR))
}

pub struct GantrySystemApp {
    state: AppState,
    report: Option<ScanReport>,
    active_tab: ActiveTab,
    app_filter: AppFilter,
    search_apps: String,
    catalog_query: String,
    catalog_results: Vec<CatalogEntry>,
    catalog_error: Option<String>,
    logs: Vec<String>,
    busy: bool,
    busy_label: String,
    busy_progress: Option<(usize, usize)>,
    toast: Option<(String, bool, Instant)>,
    show_settings: bool,
    startup_enabled: bool,
    start_hidden_in_tray: bool,
    exiting: bool,
    last_check_at: Instant,
    prev_update_count: Option<usize>,

    // Custom program form fields
    custom_mode: AddCustomMode,
    custom_name: String,
    custom_target: String,
    custom_extra: String,
    custom_ver: String,
    custom_admin: bool,

    logo_tex: Option<TextureHandle>,
    worker: WorkerHandle,
    tray: TrayController,
}

impl GantrySystemApp {
    pub fn new(cc: &eframe::CreationContext<'_>, start_in_tray: bool) -> Self {
        apply_obsidian_style(&cc.egui_ctx);
        let state = AppState::load();
        let worker = spawn_worker(cc.egui_ctx.clone());
        let tray = start_tray(cc.egui_ctx.clone());
        let logo_tex = load_header_texture(&cc.egui_ctx);
        let startup_enabled = is_windows_startup_enabled();

        let _ = worker.tx.send(WorkerCmd::ScanAll(state.clone()));

        if start_in_tray {
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        let _ = tray.info();

        Self {
            state,
            report: None,
            active_tab: ActiveTab::Updates,
            app_filter: AppFilter::All,
            search_apps: String::new(),
            catalog_query: String::new(),
            catalog_results: Vec::new(),
            catalog_error: None,
            logs: vec![format!("{APP_NAME} v{APP_VERSION} started.")],
            busy: true,
            busy_label: "Scanning installed apps and dev platforms...".to_string(),
            busy_progress: None,
            toast: None,
            show_settings: false,
            startup_enabled,
            start_hidden_in_tray: start_in_tray,
            exiting: false,
            last_check_at: Instant::now(),
            prev_update_count: None,
            custom_mode: AddCustomMode::GitHubRepo,
            custom_name: String::new(),
            custom_target: String::new(),
            custom_extra: String::new(),
            custom_ver: String::new(),
            custom_admin: false,
            logo_tex,
            worker,
            tray,
        }
    }

    fn push_toast(&mut self, msg: String, ok: bool) {
        self.toast = Some((msg, ok, Instant::now()));
    }

    fn eligible_updates(&self) -> Vec<ManagedItem> {
        let Some(rep) = &self.report else {
            return Vec::new();
        };
        rep.items
            .iter()
            .filter(|i| {
                i.has_update
                    && !self.state.is_ignored(&i.key)
                    && !self.state.is_pinned(&i.key)
            })
            .cloned()
            .collect()
    }

    fn visible_update_count(&self) -> usize {
        let Some(rep) = &self.report else {
            return 0;
        };
        rep.items
            .iter()
            .filter(|i| i.has_update && !self.state.is_ignored(&i.key))
            .count()
    }

    fn trigger_scan(&mut self) {
        if self.busy {
            return;
        }
        self.last_check_at = Instant::now();
        let _ = self.worker.tx.send(WorkerCmd::ScanAll(self.state.clone()));
    }

    fn trigger_update_all(&mut self) {
        if self.busy {
            return;
        }
        let items = self.eligible_updates();
        if items.is_empty() {
            self.push_toast("No unpinned updates ready.".to_string(), true);
            return;
        }
        let _ = self.worker.tx.send(WorkerCmd::UpgradeAll {
            items,
            silent: self.state.silent_winget_upgrades,
        });
    }

    fn save_state(&mut self) {
        if let Err(e) = self.state.save() {
            self.push_toast(format!("Failed to save state: {e}"), false);
        }
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.worker.rx.try_recv() {
            match ev {
                WorkerEvent::ScanFinished(rep) => {
                    let count = rep
                        .items
                        .iter()
                        .filter(|i| i.has_update && !self.state.is_ignored(&i.key))
                        .count();
                    self.state.last_scan_utc = Some(rep.scanned_at_utc.clone());
                    let _ = self.state.save();

                    let tip = if count == 0 {
                        format!("{APP_NAME} - Up to date")
                    } else if count == 1 {
                        format!("{APP_NAME} - 1 update available")
                    } else {
                        format!("{APP_NAME} - {count} updates available")
                    };
                    self.tray.update_tooltip(&tip);

                    if count > 0 && self.prev_update_count.is_some_and(|prev| count > prev) {
                        self.tray.notify_balloon(
                            &format!("{count} Updates Ready"),
                            "Open Gantry: System Edition to review and update.",
                        );
                    }
                    self.prev_update_count = Some(count);
                    self.report = Some(rep);
                    self.last_check_at = Instant::now();
                }
                WorkerEvent::CatalogFinished(res) => match res {
                    Ok(list) => {
                        self.catalog_error = None;
                        self.catalog_results = list;
                    }
                    Err(e) => {
                        self.catalog_error = Some(e);
                        self.catalog_results.clear();
                    }
                },
                WorkerEvent::LogLine(line) => {
                    self.logs.push(line);
                    if self.logs.len() > 2500 {
                        let excess = self.logs.len() - 2500;
                        self.logs.drain(0..excess);
                    }
                }
                WorkerEvent::BusyChanged {
                    busy,
                    label,
                    progress,
                } => {
                    self.busy = busy;
                    self.busy_label = label;
                    self.busy_progress = progress;
                }
                WorkerEvent::ActionFinished {
                    ok,
                    summary,
                    rescan,
                } => {
                    self.push_toast(summary.clone(), ok);
                    self.logs.push(summary);
                    if rescan {
                        let _ = self.worker.tx.send(WorkerCmd::ScanAll(self.state.clone()));
                    }
                }
                WorkerEvent::CustomVersionUpdated { id, version } => {
                    for cp in &mut self.state.custom_programs {
                        if cp.id == id {
                            match &mut cp.kind {
                                CustomKind::GitHubRepo {
                                    installed_version, ..
                                } => *installed_version = version.clone(),
                                CustomKind::GantryFeed {
                                    installed_version, ..
                                } => *installed_version = version.clone(),
                                CustomKind::ShellCommand { .. } => {}
                            }
                        }
                    }
                    self.save_state();
                }
            }
        }

        for tev in self.tray.poll() {
            match tev {
                TrayEvent::OpenWindow => {
                    self.start_hidden_in_tray = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                TrayEvent::CheckUpdates => {
                    self.trigger_scan();
                }
                TrayEvent::UpdateAll => {
                    self.start_hidden_in_tray = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    self.trigger_update_all();
                }
                TrayEvent::ToggleWindowsStartup => {
                    let target = !self.startup_enabled;
                    match set_windows_startup_enabled(target, None) {
                        Ok(msg) => {
                            self.startup_enabled = target;
                            self.push_toast(msg, true);
                        }
                        Err(e) => self.push_toast(e, false),
                    }
                }
                TrayEvent::ExitApp => {
                    self.exiting = true;
                    self.tray.shutdown();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }

        // Scheduled background check
        if self.state.check_interval_minutes > 0 && !self.busy {
            let interval = Duration::from_secs(u64::from(self.state.check_interval_minutes) * 60);
            if self.last_check_at.elapsed() >= interval {
                self.trigger_scan();
            }
        }
    }

    fn handle_close_request(&mut self, ctx: &egui::Context) {
        if self.exiting {
            self.tray.shutdown();
            return;
        }
        if ctx.input(|i| i.viewport().close_requested()) && self.state.minimize_to_tray_on_close {
            self.start_hidden_in_tray = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.tray.notify_balloon(
                "Still Running in Tray",
                "Gantry: System Edition keeps checking for updates in the background.",
            );
        }
    }

    fn request_window_close(&mut self, ctx: &egui::Context) {
        if self.state.minimize_to_tray_on_close {
            self.start_hidden_in_tray = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.tray.notify_balloon(
                "Still Running in Tray",
                "Gantry: System Edition keeps checking for updates in the background.",
            );
        } else {
            self.exiting = true;
            self.tray.shutdown();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn draw_header(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, resize_started: bool) {
        let upd_count = self.visible_update_count();
        let elig_count = self.eligible_updates().len();
        let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let is_max_or_fs =
            is_max || ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let close_tooltip = if self.state.minimize_to_tray_on_close {
            "Close to Tray"
        } else {
            "Exit"
        };

        let header_resp = Frame::new()
            .fill(BG_HEADER)
            .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
            .inner_margin(Margin::symmetric(16, 10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(tex) = &self.logo_tex {
                        ui.add(
                            egui::Image::new((tex.id(), Vec2::splat(30.0)))
                                .corner_radius(CornerRadius::same(6)),
                        );
                        ui.add_space(6.0);
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("GANTRY: SYSTEM EDITION")
                                    .size(16.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            ui.add_space(4.0);
                            badge(
                                ui,
                                &format!("v{APP_VERSION}"),
                                TEXT_MUTED,
                                BG_SURFACE,
                                BORDER_HAIRLINE,
                            );
                        });
                        ui.label(
                            RichText::new("3RD-PARTY APPS & DEV PLATFORM UPDATER")
                                .size(10.5)
                                .color(TEXT_DIM),
                        );
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let mut min_x = ui.max_rect().max.x;

                        let close_resp = header_win_btn(ui, WinBtn::Close, close_tooltip);
                        min_x = min_x.min(close_resp.rect.min.x);
                        if close_resp.clicked() {
                            self.request_window_close(ctx);
                        }

                        let max_resp = header_win_btn(
                            ui,
                            WinBtn::Maximize(is_max),
                            if is_max { "Restore" } else { "Maximize" },
                        );
                        min_x = min_x.min(max_resp.rect.min.x);
                        if max_resp.clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!is_max));
                        }

                        let min_resp = header_win_btn(ui, WinBtn::Minimize, "Minimize");
                        min_x = min_x.min(min_resp.rect.min.x);
                        if min_resp.clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }

                        ui.add_space(4.0);
                        let (div_r, _) =
                            ui.allocate_exact_size(Vec2::new(1.0, 20.0), Sense::hover());
                        ui.painter()
                            .rect_filled(div_r, CornerRadius::ZERO, BORDER_HAIRLINE);
                        min_x = min_x.min(div_r.min.x);
                        ui.add_space(4.0);

                        let actions_resp = ui.scope(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;

                            if action_button(
                                ui,
                                "SETTINGS",
                                BG_BUTTON,
                                BORDER_STRONG,
                                TEXT_PRIMARY,
                                false,
                            ) {
                                self.show_settings = !self.show_settings;
                            }

                            let upd_label = format!("UPDATE ALL ({elig_count})");
                            let upd_enabled = !self.busy && elig_count > 0;
                            if action_button(
                                ui,
                                &upd_label,
                                if upd_enabled { ACCENT_GOLD } else { BG_BUTTON },
                                if upd_enabled {
                                    ACCENT_GOLD
                                } else {
                                    BORDER_HAIRLINE
                                },
                                if upd_enabled {
                                    Color32::from_rgb(15, 16, 20)
                                } else {
                                    TEXT_DIM
                                },
                                true,
                            ) && upd_enabled
                            {
                                self.trigger_update_all();
                            }

                            let check_enabled = !self.busy;
                            if action_button(
                                ui,
                                if self.busy { "SCANNING..." } else { "CHECK ALL" },
                                BG_BUTTON,
                                BORDER_STRONG,
                                if check_enabled { ACCENT_CYAN } else { TEXT_DIM },
                                false,
                            ) && check_enabled
                            {
                                self.trigger_scan();
                            }

                            if self.report.is_some() {
                                if upd_count > 0 {
                                    badge(
                                        ui,
                                        &format!("{upd_count} UPDATES READY"),
                                        ACCENT_GOLD,
                                        ACCENT_GOLD_BG,
                                        Color32::from_rgb(120, 92, 32),
                                    );
                                } else {
                                    badge(
                                        ui,
                                        "ALL UP TO DATE",
                                        ACCENT_EMERALD,
                                        ACCENT_EMERALD_BG,
                                        Color32::from_rgb(28, 92, 68),
                                    );
                                }
                            }
                        });
                        min_x = min_x.min(actions_resp.response.rect.min.x);
                        min_x
                    })
                    .inner
                })
                .inner
            });

        let right_min_x = header_resp.inner;
        let top_inset = if is_max_or_fs { 0.0 } else { RESIZE_EDGE };
        let drag_rect = Rect::from_min_max(
            Pos2::new(
                header_resp.response.rect.min.x,
                header_resp.response.rect.min.y + top_inset,
            ),
            Pos2::new(
                (right_min_x - 6.0).max(header_resp.response.rect.min.x),
                header_resp.response.rect.max.y,
            ),
        );
        let drag_resp = ui.interact(
            drag_rect,
            ui.id().with("system_titlebar_drag"),
            Sense::click_and_drag(),
        );
        if !resize_started {
            if drag_resp.double_clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!is_max));
            } else if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
        }
    }

    fn draw_tabs(&mut self, ui: &mut egui::Ui) {
        let upd_count = self.visible_update_count();
        let dev_count = self.report.as_ref().map(|r| r.dev_platforms_count).unwrap_or(0);
        let all_count = self.report.as_ref().map(|r| r.total_items).unwrap_or(0);
        let custom_count = self.state.custom_programs.len();

        Frame::new()
            .fill(BG_SURFACE)
            .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
            .inner_margin(Margin::symmetric(14, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    tab_btn(ui, &mut self.active_tab, ActiveTab::Updates, &format!("UPDATES ({upd_count})"));
                    tab_btn(ui, &mut self.active_tab, ActiveTab::DevPlatforms, &format!("DEV PLATFORMS ({dev_count})"));
                    tab_btn(ui, &mut self.active_tab, ActiveTab::AllApps, &format!("ALL APPS ({all_count})"));
                    tab_btn(ui, &mut self.active_tab, ActiveTab::Catalog, "CATALOG / ADD");
                    tab_btn(ui, &mut self.active_tab, ActiveTab::Custom, &format!("CUSTOM ({custom_count})"));
                    tab_btn(ui, &mut self.active_tab, ActiveTab::Logs, "LOGS");

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some((msg, ok, ts)) = &self.toast {
                            if ts.elapsed() < Duration::from_secs(7) {
                                ui.label(
                                    RichText::new(msg)
                                        .size(11.5)
                                        .color(if *ok { ACCENT_EMERALD } else { ACCENT_RED }),
                                );
                            }
                        } else if let Some(rep) = &self.report {
                            ui.label(
                                RichText::new(format!(
                                    "{} items scanned in {} ms",
                                    rep.total_items, rep.duration_ms
                                ))
                                .size(11.0)
                                .color(TEXT_DIM),
                            );
                        }
                    });
                });
            });
    }

    fn draw_updates_tab(&mut self, ui: &mut egui::Ui) {
        let Some(rep) = self.report.clone() else {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new("Scanning installed programs and dev toolchains...")
                        .size(14.0)
                        .color(TEXT_MUTED),
                );
            });
            return;
        };

        let items: Vec<ManagedItem> = rep
            .items
            .into_iter()
            .filter(|i| i.has_update && !self.state.is_ignored(&i.key))
            .collect();

        if items.is_empty() {
            Frame::new()
                .fill(BG_CARD)
                .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(24))
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("Everything tracked here is up to date.")
                                .size(15.0)
                                .strong()
                                .color(ACCENT_EMERALD),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "Check ALL APPS to review all installed software, or CATALOG / ADD to install new tools.",
                            )
                            .size(12.0)
                            .color(TEXT_MUTED),
                        );
                    });
                });
            return;
        }

        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            for item in items {
                self.draw_item_card(ui, &item, true);
            }
        });
    }

    fn draw_dev_platforms_tab(&mut self, ui: &mut egui::Ui) {
        let Some(rep) = self.report.clone() else {
            ui.label(RichText::new("Scanning dev platforms...").color(TEXT_MUTED));
            return;
        };

        let mut dev_items: Vec<ManagedItem> = rep
            .items
            .into_iter()
            .filter(|i| i.category == Category::DevPlatform)
            .collect();
        // Put direct CLI probes (`dev:*`) at the top
        dev_items.sort_by_key(|i| (!i.key.starts_with("dev:"), !i.has_update, i.name.to_ascii_lowercase()));

        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.label(
                RichText::new(
                    "Detected toolchains and developer apps. Project Python virtualenvs are never modified.",
                )
                .size(11.5)
                .color(TEXT_MUTED),
            );
            ui.add_space(6.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            for item in dev_items {
                self.draw_item_card(ui, &item, false);
            }
        });
    }

    fn draw_all_apps_tab(&mut self, ui: &mut egui::Ui) {
        let Some(rep) = self.report.clone() else {
            ui.label(RichText::new("Scanning installed apps...").color(TEXT_MUTED));
            return;
        };

        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.search_apps)
                    .hint_text("Filter by name, package ID, or provider...")
                    .desired_width(280.0),
            );
            ui.add_space(8.0);
            for f in [
                AppFilter::All,
                AppFilter::Winget,
                AppFilter::DevAndSdks,
                AppFilter::StoreMsix,
                AppFilter::StandaloneArp,
                AppFilter::Pinned,
                AppFilter::Ignored,
            ] {
                let selected = self.app_filter == f;
                if action_button(
                    ui,
                    f.label(),
                    if selected { ACCENT_CYAN_BG } else { BG_BUTTON },
                    if selected { ACCENT_CYAN } else { BORDER_HAIRLINE },
                    if selected { ACCENT_CYAN } else { TEXT_MUTED },
                    false,
                ) {
                    self.app_filter = f;
                }
            }
        });
        ui.add_space(8.0);

        let q = self.search_apps.trim().to_ascii_lowercase();
        let filtered: Vec<ManagedItem> = rep
            .items
            .into_iter()
            .filter(|i| {
                let match_filter = match self.app_filter {
                    AppFilter::All => true,
                    AppFilter::Winget => i.provider == Provider::Winget,
                    AppFilter::DevAndSdks => i.category == Category::DevPlatform,
                    AppFilter::StoreMsix => {
                        matches!(i.provider, Provider::MsStore | Provider::UnmanagedMsix)
                    }
                    AppFilter::StandaloneArp => i.provider == Provider::UnmanagedArp,
                    AppFilter::Pinned => self.state.is_pinned(&i.key),
                    AppFilter::Ignored => self.state.is_ignored(&i.key),
                };
                if !match_filter {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                i.name.to_ascii_lowercase().contains(&q)
                    || i.id.to_ascii_lowercase().contains(&q)
                    || i.provider.label().contains(&q)
                    || i.details.to_ascii_lowercase().contains(&q)
            })
            .collect();

        ui.label(
            RichText::new(format!("Showing {} matching items", filtered.len()))
                .size(11.0)
                .color(TEXT_DIM),
        );
        ui.add_space(4.0);

        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for item in filtered {
                self.draw_item_card(ui, &item, false);
            }
        });
    }

    fn draw_catalog_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let enter = ui
                .add(
                    egui::TextEdit::singleline(&mut self.catalog_query)
                        .hint_text("Search any Windows app or dev tool in winget (e.g. 7-Zip, Wireshark, ripgrep)...")
                        .desired_width(500.0),
                )
                .lost_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter));

            let do_search = enter
                || action_button(
                    ui,
                    "SEARCH WINGET",
                    ACCENT_CYAN_BG,
                    ACCENT_CYAN,
                    ACCENT_CYAN,
                    true,
                );
            if do_search && !self.busy && !self.catalog_query.trim().is_empty() {
                let _ = self.worker.tx.send(WorkerCmd::SearchCatalog {
                    query: self.catalog_query.clone(),
                });
            }
        });

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Quick searches:").size(11.0).color(TEXT_DIM));
            for preset in [
                "Microsoft.PowerToys",
                "7zip.7zip",
                "VideoLAN.VLC",
                "Sysinternals",
                "BurntSushi.ripgrep",
                "Docker.DockerDesktop",
                "OBSProject.OBSStudio",
                "Wireshark",
            ] {
                if action_button(ui, preset, BG_BUTTON, BORDER_HAIRLINE, TEXT_MUTED, false)
                    && !self.busy
                {
                    self.catalog_query = preset.to_string();
                    let _ = self.worker.tx.send(WorkerCmd::SearchCatalog {
                        query: preset.to_string(),
                    });
                }
            }
        });

        ui.add_space(8.0);
        if let Some(err) = &self.catalog_error {
            ui.label(RichText::new(format!("Search error: {err}")).color(ACCENT_RED));
        }

        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for entry in self.catalog_results.clone() {
                Frame::new()
                    .fill(BG_CARD)
                    .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(&entry.name)
                                            .size(13.0)
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    );
                                    badge(
                                        ui,
                                        if entry.source.is_empty() {
                                            "winget"
                                        } else {
                                            &entry.source
                                        },
                                        ACCENT_CYAN,
                                        ACCENT_CYAN_BG,
                                        BORDER_STRONG,
                                    );
                                });
                                ui.label(
                                    RichText::new(format!(
                                        "{}  |  v{}{}",
                                        entry.id,
                                        entry.version,
                                        if entry.extra.is_empty() {
                                            String::new()
                                        } else {
                                            format!("  |  {}", entry.extra)
                                        }
                                    ))
                                    .size(11.0)
                                    .color(TEXT_MUTED),
                                );
                            });

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if action_button(
                                    ui,
                                    "ADMIN INSTALL",
                                    BG_BUTTON,
                                    BORDER_STRONG,
                                    TEXT_MUTED,
                                    false,
                                ) && !self.busy
                                {
                                    let _ = self.worker.tx.send(WorkerCmd::InstallWinget {
                                        id: entry.id.clone(),
                                        name: entry.name.clone(),
                                        source: entry.source.clone(),
                                        elevated: true,
                                    });
                                }
                                if action_button(
                                    ui,
                                    "INSTALL",
                                    ACCENT_GOLD,
                                    ACCENT_GOLD,
                                    Color32::from_rgb(15, 16, 20),
                                    true,
                                ) && !self.busy
                                {
                                    let _ = self.worker.tx.send(WorkerCmd::InstallWinget {
                                        id: entry.id.clone(),
                                        name: entry.name.clone(),
                                        source: entry.source.clone(),
                                        elevated: false,
                                    });
                                }
                            });
                        });
                    });
            }
        });
    }

    fn draw_custom_tab(&mut self, ui: &mut egui::Ui) {
        Frame::new()
            .fill(BG_CARD)
            .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Add Any Program, GitHub Repo, Gantry Feed, or Custom Updater")
                        .size(13.5)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.custom_mode, AddCustomMode::GitHubRepo, "GitHub Release");
                    ui.selectable_value(&mut self.custom_mode, AddCustomMode::GantryFeed, "Gantry Feed URL");
                    ui.selectable_value(&mut self.custom_mode, AddCustomMode::ShellCommand, "Custom Shell Command");
                });
                ui.add_space(6.0);

                egui::Grid::new("custom_add_grid")
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Display Name:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.custom_name)
                                .hint_text("e.g. Gantry or My Custom Tool")
                                .desired_width(360.0),
                        );
                        ui.end_row();

                        match self.custom_mode {
                            AddCustomMode::GitHubRepo => {
                                ui.label("GitHub Repo (owner/repo):");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.custom_target)
                                        .hint_text("e.g. sworrl/Gantry")
                                        .desired_width(360.0),
                                );
                                ui.end_row();
                                ui.label("Asset Filter (optional):");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.custom_extra)
                                        .hint_text("e.g. .exe or win64.zip")
                                        .desired_width(360.0),
                                );
                                ui.end_row();
                                ui.label("Installed Version:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.custom_ver)
                                        .hint_text("e.g. v0.3.0")
                                        .desired_width(200.0),
                                );
                                ui.end_row();
                            }
                            AddCustomMode::GantryFeed => {
                                ui.label("releases.json URL:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.custom_target)
                                        .hint_text("https://.../releases.json")
                                        .desired_width(440.0),
                                );
                                ui.end_row();
                                ui.label("Installed Version:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.custom_ver)
                                        .hint_text("e.g. 1.0.0")
                                        .desired_width(200.0),
                                );
                                ui.end_row();
                            }
                            AddCustomMode::ShellCommand => {
                                ui.label("Version Check Cmd (optional):");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.custom_extra)
                                        .hint_text("e.g. mytool --version")
                                        .desired_width(440.0),
                                );
                                ui.end_row();
                                ui.label("Update Command:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.custom_target)
                                        .hint_text("e.g. choco upgrade mytool -y")
                                        .desired_width(440.0),
                                );
                                ui.end_row();
                                ui.label("Elevation:");
                                ui.checkbox(&mut self.custom_admin, "Run update command as admin (UAC)");
                                ui.end_row();
                            }
                        }
                    });

                ui.add_space(8.0);
                if action_button(
                    ui,
                    "ADD & CHECK",
                    ACCENT_GOLD,
                    ACCENT_GOLD,
                    Color32::from_rgb(15, 16, 20),
                    true,
                ) {
                    let name = self.custom_name.trim().to_string();
                    let target = self.custom_target.trim().to_string();
                    if name.is_empty() || target.is_empty() {
                        self.push_toast("Enter both a display name and target.".to_string(), false);
                    } else {
                        let slug = name
                            .to_ascii_lowercase()
                            .chars()
                            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                            .collect::<String>();
                        let id = format!("{slug}-{}", chrono::Utc::now().timestamp() % 10000);
                        let (kind, cat) = match self.custom_mode {
                            AddCustomMode::GitHubRepo => (
                                CustomKind::GitHubRepo {
                                    repo: target,
                                    asset_filter: self.custom_extra.trim().to_string(),
                                    installed_version: self.custom_ver.trim().to_string(),
                                },
                                Category::CustomProgram,
                            ),
                            AddCustomMode::GantryFeed => (
                                CustomKind::GantryFeed {
                                    feed_url: target,
                                    installed_version: self.custom_ver.trim().to_string(),
                                },
                                Category::GantrySuite,
                            ),
                            AddCustomMode::ShellCommand => (
                                CustomKind::ShellCommand {
                                    check_cmd: self.custom_extra.trim().to_string(),
                                    update_cmd: target,
                                    run_as_admin: self.custom_admin,
                                },
                                Category::CustomProgram,
                            ),
                        };
                        self.state.custom_programs.push(CustomProgram {
                            id,
                            name,
                            category: cat,
                            kind,
                        });
                        self.save_state();
                        self.custom_name.clear();
                        self.custom_target.clear();
                        self.custom_extra.clear();
                        self.custom_ver.clear();
                        self.custom_admin = false;
                        self.trigger_scan();
                    }
                }
            });

        ui.add_space(10.0);
        let list = self.state.custom_programs.clone();
        if list.is_empty() {
            ui.label(
                RichText::new("No custom entries added yet.")
                    .size(12.0)
                    .color(TEXT_DIM),
            );
            return;
        }

        let mut remove_id: Option<String> = None;
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for cp in &list {
                Frame::new()
                    .fill(BG_CARD)
                    .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(&cp.name)
                                        .size(13.0)
                                        .strong()
                                        .color(TEXT_PRIMARY),
                                );
                                let desc = match &cp.kind {
                                    CustomKind::GitHubRepo {
                                        repo,
                                        installed_version,
                                        ..
                                    } => format!("GitHub repo: {repo} | installed: {installed_version}"),
                                    CustomKind::GantryFeed {
                                        feed_url,
                                        installed_version,
                                    } => format!("Gantry feed: {feed_url} | installed: {installed_version}"),
                                    CustomKind::ShellCommand { update_cmd, .. } => {
                                        format!("Command: {update_cmd}")
                                    }
                                };
                                ui.label(RichText::new(desc).size(11.0).color(TEXT_MUTED));
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if action_button(ui, "REMOVE", BG_BUTTON, BORDER_HAIRLINE, ACCENT_RED, false) {
                                    remove_id = Some(cp.id.clone());
                                }
                            });
                        });
                    });
            }
        });

        if let Some(id) = remove_id {
            self.state.custom_programs.retain(|c| c.id != id);
            self.save_state();
            self.trigger_scan();
        }
    }

    fn draw_logs_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if action_button(ui, "COPY LOG", BG_BUTTON, BORDER_STRONG, TEXT_PRIMARY, false) {
                ui.ctx().copy_text(self.logs.join("\n"));
                self.push_toast("Copied log to clipboard.".to_string(), true);
            }
            if action_button(ui, "CLEAR", BG_BUTTON, BORDER_HAIRLINE, TEXT_MUTED, false) {
                self.logs.clear();
            }
            if action_button(ui, "OPEN DATA FOLDER", BG_BUTTON, BORDER_HAIRLINE, TEXT_MUTED, false) {
                open_data_folder();
            }
        });
        ui.add_space(6.0);
        Frame::new()
            .fill(Color32::from_rgb(8, 9, 12))
            .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for line in &self.logs {
                            let color = if line.starts_with("FAIL") || line.contains("error") {
                                ACCENT_RED
                            } else if line.starts_with("WARN") {
                                ACCENT_AMBER
                            } else if line.starts_with("OK:") || line.contains("succeeded") {
                                ACCENT_EMERALD
                            } else if line.starts_with('>') || line.starts_with("[UAC]") {
                                ACCENT_CYAN
                            } else {
                                TEXT_MUTED
                            };
                            ui.label(
                                RichText::new(line)
                                    .font(FontId::monospace(11.5))
                                    .color(color),
                            );
                        }
                    });
            });
    }

    fn draw_item_card(&mut self, ui: &mut egui::Ui, item: &ManagedItem, emphasize_update: bool) {
        let pinned = self.state.is_pinned(&item.key);
        let ignored = self.state.is_ignored(&item.key);

        let border = if item.has_update && emphasize_update && !pinned {
            Color32::from_rgb(104, 84, 34)
        } else {
            BORDER_HAIRLINE
        };

        Frame::new()
            .fill(BG_CARD)
            .stroke(Stroke::new(1.0_f32, border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(&item.name)
                                    .size(13.5)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            badge(
                                ui,
                                item.provider.label(),
                                if item.category == Category::DevPlatform {
                                    ACCENT_CYAN
                                } else {
                                    TEXT_MUTED
                                },
                                if item.category == Category::DevPlatform {
                                    ACCENT_CYAN_BG
                                } else {
                                    BG_SURFACE
                                },
                                BORDER_HAIRLINE,
                            );
                            if item.needs_elevation {
                                badge(ui, "UAC", ACCENT_AMBER, Color32::from_rgb(44, 30, 12), Color32::from_rgb(94, 64, 24));
                            }
                            if pinned {
                                badge(ui, "PINNED", ACCENT_GOLD, ACCENT_GOLD_BG, Color32::from_rgb(104, 84, 34));
                            }
                            if ignored {
                                badge(ui, "IGNORED", TEXT_DIM, BG_SURFACE, BORDER_HAIRLINE);
                            }
                        });

                        let ver_text = if let Some(avail) = &item.available_version {
                            format!("{}  ->  {}", item.installed_version, avail)
                        } else {
                            item.installed_version.clone()
                        };
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(ver_text)
                                    .font(FontId::monospace(11.5))
                                    .color(if item.has_update {
                                        ACCENT_GOLD
                                    } else {
                                        ACCENT_EMERALD
                                    }),
                            );
                            ui.label(
                                RichText::new(format!("  |  {}", item.id))
                                    .font(FontId::monospace(10.5))
                                    .color(TEXT_DIM),
                            );
                        });

                        if !item.details.is_empty() {
                            ui.label(
                                RichText::new(&item.details)
                                    .size(11.0)
                                    .color(TEXT_MUTED),
                            );
                        }
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;

                        if action_button(
                            ui,
                            if ignored { "UNIGNORE" } else { "IGNORE" },
                            BG_BUTTON,
                            BORDER_HAIRLINE,
                            TEXT_DIM,
                            false,
                        ) {
                            self.state.toggle_ignore(&item.key);
                            self.save_state();
                        }

                        if action_button(
                            ui,
                            if pinned { "UNPIN" } else { "PIN" },
                            BG_BUTTON,
                            if pinned { ACCENT_GOLD } else { BORDER_HAIRLINE },
                            if pinned { ACCENT_GOLD } else { TEXT_MUTED },
                            false,
                        ) {
                            self.state.toggle_pin(&item.key);
                            self.save_state();
                        }

                        if item.provider == Provider::UnmanagedArp {
                            if action_button(
                                ui,
                                "FIND IN CATALOG",
                                BG_BUTTON,
                                BORDER_STRONG,
                                ACCENT_CYAN,
                                false,
                            ) && !self.busy
                            {
                                self.catalog_query = item.name.clone();
                                self.active_tab = ActiveTab::Catalog;
                                let _ = self.worker.tx.send(WorkerCmd::SearchCatalog {
                                    query: item.name.clone(),
                                });
                            }
                        } else if item.provider.is_winget_managed() && !item.has_update {
                            if action_button(
                                ui,
                                "UNINSTALL",
                                BG_BUTTON,
                                BORDER_HAIRLINE,
                                ACCENT_RED,
                                false,
                            ) && !self.busy
                            {
                                let _ = self.worker.tx.send(WorkerCmd::UninstallWinget {
                                    id: item.id.clone(),
                                    name: item.name.clone(),
                                });
                            }
                        }

                        let can_update = item.provider != Provider::UnmanagedArp
                            && item.provider != Provider::UnmanagedMsix
                            && (item.has_update
                                || matches!(
                                    item.provider,
                                    Provider::Rustup
                                        | Provider::NodeNpm
                                        | Provider::Python
                                        | Provider::Wsl
                                        | Provider::CustomCommand
                                ));

                        if can_update {
                            if action_button(
                                ui,
                                "ADMIN",
                                BG_BUTTON,
                                BORDER_STRONG,
                                ACCENT_AMBER,
                                false,
                            ) && !self.busy
                            {
                                let _ = self.worker.tx.send(WorkerCmd::UpgradeItem {
                                    item: item.clone(),
                                    elevated: true,
                                    silent: self.state.silent_winget_upgrades,
                                });
                            }

                            let btn_label = if item.provider == Provider::Python && !item.has_update {
                                "CHECK PIP"
                            } else {
                                "UPDATE"
                            };
                            if action_button(
                                ui,
                                btn_label,
                                if item.has_update { ACCENT_GOLD } else { ACCENT_CYAN_BG },
                                if item.has_update { ACCENT_GOLD } else { ACCENT_CYAN },
                                if item.has_update {
                                    Color32::from_rgb(15, 16, 20)
                                } else {
                                    ACCENT_CYAN
                                },
                                item.has_update,
                            ) && !self.busy
                            {
                                let _ = self.worker.tx.send(WorkerCmd::UpgradeItem {
                                    item: item.clone(),
                                    elevated: false,
                                    silent: self.state.silent_winget_upgrades,
                                });
                            }
                        }
                    });
                });
            });
    }

    fn draw_settings_modal(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.show_settings = false;
            return;
        }
        let mut open = self.show_settings;
        egui::Window::new("Settings")
            .title_bar(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .default_width(430.0)
            .min_width(430.0)
            .max_width(430.0)
            .frame(
                Frame::new()
                    .fill(BG_CARD)
                    .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::ZERO),
            )
            .show(ctx, |ui| {
                Frame::new()
                    .fill(BG_HEADER)
                    .corner_radius(CornerRadius {
                        nw: 6,
                        ne: 6,
                        sw: 0,
                        se: 0,
                    })
                    .inner_margin(Margin::symmetric(14, 0))
                    .show(ui, |ui| {
                        ui.set_height(36.0);
                        ui.horizontal_centered(|ui| {
                            ui.label(
                                RichText::new("SETTINGS")
                                    .size(11.5)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if header_win_btn(ui, WinBtn::Close, "Close").clicked() {
                                    open = false;
                                }
                            });
                        });
                    });
                let (hr_r, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
                ui.painter()
                    .rect_filled(hr_r, CornerRadius::ZERO, BORDER_HAIRLINE);

                Frame::new().inner_margin(Margin::same(14)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;

                    let mut startup = self.startup_enabled;
                    if ui
                        .checkbox(&mut startup, "Start with Windows (system tray)")
                        .changed()
                    {
                        match set_windows_startup_enabled(startup, None) {
                            Ok(msg) => {
                                self.startup_enabled = startup;
                                self.push_toast(msg, true);
                            }
                            Err(e) => self.push_toast(e, false),
                        }
                    }

                    let mut changed = false;
                    changed |= ui
                        .checkbox(
                            &mut self.state.minimize_to_tray_on_close,
                            "Minimize to system tray when closing window",
                        )
                        .changed();
                    changed |= ui
                        .checkbox(
                            &mut self.state.silent_winget_upgrades,
                            "Silent winget upgrades (--silent)",
                        )
                        .changed();
                    changed |= ui
                        .checkbox(
                            &mut self.state.include_npm_global,
                            "Check outdated global npm packages",
                        )
                        .changed();
                    changed |= ui
                        .checkbox(
                            &mut self.state.include_pip_global,
                            "Check outdated global pip packages (venvs are never touched)",
                        )
                        .changed();

                    ui.horizontal(|ui| {
                        ui.label("Auto-check interval:");
                        egui::ComboBox::from_id_salt("interval_combo")
                            .selected_text(match self.state.check_interval_minutes {
                                0 => "Manual only",
                                60 => "Every 1 hour",
                                240 => "Every 4 hours",
                                720 => "Every 12 hours",
                                1440 => "Daily",
                                _ => "Custom",
                            })
                            .show_ui(ui, |ui| {
                                for (mins, lbl) in [
                                    (0u32, "Manual only"),
                                    (60, "Every 1 hour"),
                                    (240, "Every 4 hours"),
                                    (720, "Every 12 hours"),
                                    (1440, "Daily"),
                                ] {
                                    if ui
                                        .selectable_value(
                                            &mut self.state.check_interval_minutes,
                                            mins,
                                            lbl,
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                }
                            });
                    });

                    if changed {
                        self.save_state();
                    }

                    ui.separator();
                    ui.horizontal(|ui| {
                        if action_button(
                            ui,
                            "OPEN DATA FOLDER",
                            BG_BUTTON,
                            BORDER_STRONG,
                            TEXT_PRIMARY,
                            false,
                        ) {
                            open_data_folder();
                        }
                        if action_button(
                            ui,
                            "EXIT APP",
                            BG_BUTTON,
                            BORDER_HAIRLINE,
                            ACCENT_RED,
                            false,
                        ) {
                            self.exiting = true;
                            self.tray.shutdown();
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                });
            });
        self.show_settings = open;
    }

    fn draw_status_bar(&self, ui: &mut egui::Ui) {
        Frame::new()
            .fill(BG_HEADER)
            .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
            .inner_margin(Margin::symmetric(14, 7))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if self.busy {
                        ui.spinner();
                        ui.label(
                            RichText::new(&self.busy_label)
                                .size(11.5)
                                .color(ACCENT_CYAN),
                        );
                        if let Some((done, total)) = self.busy_progress {
                            let frac = if total == 0 {
                                0.0
                            } else {
                                done as f32 / total as f32
                            };
                            ui.add(egui::ProgressBar::new(frac).desired_width(180.0));
                        }
                    } else if let Some(last) = self.logs.last() {
                        ui.label(
                            RichText::new(last)
                                .size(11.0)
                                .color(TEXT_DIM),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new("SWORRL  |  GPL-3.0")
                                .size(10.5)
                                .color(TEXT_DIM),
                        );
                    });
                });
            });
    }
}

impl eframe::App for GantrySystemApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events(ctx);
        self.handle_close_request(ctx);

        // When hidden in tray, skip all UI rendering and ui.spinner() so OpenGL doesn't spin CPU.
        if self.start_hidden_in_tray {
            let sleep_secs = if self.busy { 2 } else { 30 };
            ctx.request_repaint_after(Duration::from_secs(sleep_secs));
            return;
        }

        let resize_started = handle_window_resize(ctx);
        let is_max_or_fs = ctx.input(|i| {
            i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)
        });

        if self.busy {
            ctx.request_repaint_after(Duration::from_millis(200));
        }

        egui::TopBottomPanel::top("header_panel")
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                self.draw_header(ctx, ui, resize_started);
                self.draw_tabs(ui);
            });

        egui::TopBottomPanel::bottom("status_panel")
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                self.draw_status_bar(ui);
            });

        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(BG_OBSIDIAN)
                    .inner_margin(Margin::same(14)),
            )
            .show(ctx, |ui| match self.active_tab {
                ActiveTab::Updates => self.draw_updates_tab(ui),
                ActiveTab::DevPlatforms => self.draw_dev_platforms_tab(ui),
                ActiveTab::AllApps => self.draw_all_apps_tab(ui),
                ActiveTab::Catalog => self.draw_catalog_tab(ui),
                ActiveTab::Custom => self.draw_custom_tab(ui),
                ActiveTab::Logs => self.draw_logs_tab(ui),
            });

        self.draw_settings_modal(ctx);

        if !is_max_or_fs {
            let border_painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("gantry_system_frameless_border"),
            ));
            border_painter.rect_stroke(
                ctx.screen_rect(),
                CornerRadius::ZERO,
                Stroke::new(1.0_f32, BORDER_HAIRLINE),
                StrokeKind::Inside,
            );
        }
    }
}

const RESIZE_EDGE: f32 = 5.0;
const RESIZE_CORNER: f32 = 12.0;

fn detect_resize_direction(screen: Rect, pos: Pos2) -> Option<ResizeDirection> {
    if !screen.contains(pos) {
        return None;
    }
    let on_left = pos.x <= screen.min.x + RESIZE_EDGE;
    let on_right = pos.x >= screen.max.x - RESIZE_EDGE;
    let on_top = pos.y <= screen.min.y + RESIZE_EDGE;
    let on_bottom = pos.y >= screen.max.y - RESIZE_EDGE;
    if !(on_left || on_right || on_top || on_bottom) {
        return None;
    }

    let near_left = pos.x <= screen.min.x + RESIZE_CORNER;
    let near_right = pos.x >= screen.max.x - RESIZE_CORNER;
    let near_top = pos.y <= screen.min.y + RESIZE_CORNER;
    let near_bottom = pos.y >= screen.max.y - RESIZE_CORNER;

    if near_left && near_top {
        Some(ResizeDirection::NorthWest)
    } else if near_right && near_top {
        Some(ResizeDirection::NorthEast)
    } else if near_left && near_bottom {
        Some(ResizeDirection::SouthWest)
    } else if near_right && near_bottom {
        Some(ResizeDirection::SouthEast)
    } else if on_left {
        Some(ResizeDirection::West)
    } else if on_right {
        Some(ResizeDirection::East)
    } else if on_top {
        Some(ResizeDirection::North)
    } else {
        Some(ResizeDirection::South)
    }
}

fn handle_window_resize(ctx: &egui::Context) -> bool {
    let is_max_or_fs = ctx.input(|i| {
        i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)
    });
    if is_max_or_fs || ctx.is_using_pointer() {
        return false;
    }
    if let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) {
        if let Some(dir) = detect_resize_direction(ctx.screen_rect(), pos) {
            let cursor = match dir {
                ResizeDirection::NorthWest | ResizeDirection::SouthEast => {
                    egui::CursorIcon::ResizeNwSe
                }
                ResizeDirection::NorthEast | ResizeDirection::SouthWest => {
                    egui::CursorIcon::ResizeNeSw
                }
                ResizeDirection::East | ResizeDirection::West => egui::CursorIcon::ResizeHorizontal,
                ResizeDirection::North | ResizeDirection::South => egui::CursorIcon::ResizeVertical,
            };
            ctx.set_cursor_icon(cursor);
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
                return true;
            }
        }
    }
    false
}

enum WinBtn {
    Minimize,
    Maximize(bool),
    Close,
}

fn header_win_btn(ui: &mut egui::Ui, kind: WinBtn, tooltip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(32.0, 28.0), Sense::click());
    let hovered = resp.hovered();
    let bg_fill = if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        match kind {
            WinBtn::Close => Color32::from_rgb(185, 28, 28),
            _ => Color32::from_rgb(32, 35, 44),
        }
    } else {
        BG_HEADER
    };
    if hovered {
        ui.painter().rect_filled(rect, CornerRadius::ZERO, bg_fill);
    }
    let icon_col = if hovered {
        match kind {
            WinBtn::Close => Color32::WHITE,
            _ => TEXT_PRIMARY,
        }
    } else {
        TEXT_MUTED
    };
    let c = rect.center();
    let st = Stroke::new(1.2_f32, icon_col);
    match kind {
        WinBtn::Minimize => {
            ui.painter().line_segment(
                [Pos2::new(c.x - 5.0, c.y + 3.0), Pos2::new(c.x + 5.0, c.y + 3.0)],
                st,
            );
        }
        WinBtn::Maximize(false) => {
            ui.painter().rect_stroke(
                Rect::from_center_size(c, Vec2::new(9.0, 9.0)),
                CornerRadius::ZERO,
                st,
                StrokeKind::Inside,
            );
        }
        WinBtn::Maximize(true) => {
            let back = Rect::from_center_size(Pos2::new(c.x + 1.5, c.y - 1.5), Vec2::new(7.0, 7.0));
            ui.painter()
                .rect_stroke(back, CornerRadius::ZERO, st, StrokeKind::Inside);
            let front = Rect::from_center_size(Pos2::new(c.x - 1.0, c.y + 1.5), Vec2::new(7.0, 7.0));
            ui.painter().rect_filled(front, CornerRadius::ZERO, bg_fill);
            ui.painter()
                .rect_stroke(front, CornerRadius::ZERO, st, StrokeKind::Inside);
        }
        WinBtn::Close => {
            ui.painter().line_segment(
                [Pos2::new(c.x - 4.5, c.y - 4.5), Pos2::new(c.x + 4.5, c.y + 4.5)],
                st,
            );
            ui.painter().line_segment(
                [Pos2::new(c.x + 4.5, c.y - 4.5), Pos2::new(c.x - 4.5, c.y + 4.5)],
                st,
            );
        }
    }
    resp.on_hover_text(tooltip)
}

fn apply_obsidian_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_OBSIDIAN;
    visuals.window_fill = BG_CARD;
    visuals.extreme_bg_color = BG_SURFACE;
    visuals.faint_bg_color = BG_CARD;
    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_HAIRLINE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.bg_fill = BG_BUTTON;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_HAIRLINE);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(30, 33, 42);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.widgets.active.bg_fill = Color32::from_rgb(38, 42, 54);
    visuals.selection.bg_fill = ACCENT_CYAN_BG;
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_CYAN);
    ctx.set_visuals(visuals);
}

fn badge(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32, border: Color32) {
    Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(10.0).strong().color(fg));
        });
}

fn action_button(
    ui: &mut egui::Ui,
    text: &str,
    bg: Color32,
    border: Color32,
    fg: Color32,
    strong: bool,
) -> bool {
    let rt = if strong {
        RichText::new(text).size(11.0).strong().color(fg)
    } else {
        RichText::new(text).size(11.0).color(fg)
    };
    let btn = egui::Button::new(rt)
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(5))
        .min_size(Vec2::new(0.0, 26.0));
    ui.add(btn).clicked()
}

fn tab_btn(ui: &mut egui::Ui, active: &mut ActiveTab, target: ActiveTab, label: &str) {
    let is_active = *active == target;
    let bg = if is_active { ACCENT_CYAN_BG } else { Color32::TRANSPARENT };
    let border = if is_active {
        ACCENT_CYAN
    } else {
        Color32::TRANSPARENT
    };
    let fg = if is_active { ACCENT_CYAN } else { TEXT_MUTED };
    if action_button(ui, label, bg, border, fg, is_active) {
        *active = target;
    }
}

#[cfg(test)]
mod tests {
    use super::detect_resize_direction;
    use egui::{pos2, Rect, ResizeDirection};

    #[test]
    fn detect_resize_direction_edges_corners_and_interior() {
        let screen = Rect::from_min_max(pos2(0.0, 0.0), pos2(1120.0, 740.0));

        assert_eq!(detect_resize_direction(screen, pos2(560.0, 370.0)), None);
        assert_eq!(detect_resize_direction(screen, pos2(-2.0, 100.0)), None);
        assert_eq!(detect_resize_direction(screen, pos2(1122.0, 100.0)), None);

        assert_eq!(
            detect_resize_direction(screen, pos2(2.0, 370.0)),
            Some(ResizeDirection::West)
        );
        assert_eq!(
            detect_resize_direction(screen, pos2(1118.0, 370.0)),
            Some(ResizeDirection::East)
        );
        assert_eq!(
            detect_resize_direction(screen, pos2(560.0, 2.0)),
            Some(ResizeDirection::North)
        );
        assert_eq!(
            detect_resize_direction(screen, pos2(560.0, 738.0)),
            Some(ResizeDirection::South)
        );

        assert_eq!(
            detect_resize_direction(screen, pos2(2.0, 8.0)),
            Some(ResizeDirection::NorthWest)
        );
        assert_eq!(
            detect_resize_direction(screen, pos2(1118.0, 8.0)),
            Some(ResizeDirection::NorthEast)
        );
        assert_eq!(
            detect_resize_direction(screen, pos2(2.0, 732.0)),
            Some(ResizeDirection::SouthWest)
        );
        assert_eq!(
            detect_resize_direction(screen, pos2(1118.0, 732.0)),
            Some(ResizeDirection::SouthEast)
        );
    }
}
