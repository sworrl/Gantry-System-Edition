use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    OpenWindow,
    CheckUpdates,
    UpdateAll,
    ToggleWindowsStartup,
    ExitApp,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TrayRegistrationInfo {
    pub hwnd: usize,
    pub hicon: usize,
    pub nim_add_ok: bool,
    pub last_error: u32,
    pub shell_tray_found: bool,
}

#[cfg(windows)]
pub struct SingleInstanceGuard {
    handle: usize,
}

#[cfg(windows)]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(
                    self.handle as windows_sys::Win32::Foundation::HANDLE,
                );
            }
        }
    }
}

#[cfg(not(windows))]
pub struct SingleInstanceGuard;

pub enum SingleInstanceResult {
    Primary(SingleInstanceGuard),
    AlreadyRunning,
}

pub fn acquire_single_instance(wake_existing: bool) -> SingleInstanceResult {
    #[cfg(windows)]
    {
        win_tray::acquire_single_instance(wake_existing)
    }
    #[cfg(not(windows))]
    {
        let _ = wake_existing;
        SingleInstanceResult::Primary(SingleInstanceGuard)
    }
}

pub fn verify_tray_registration() -> Result<TrayRegistrationInfo, String> {
    #[cfg(windows)]
    {
        win_tray::verify_tray_registration()
    }
    #[cfg(not(windows))]
    {
        Ok(TrayRegistrationInfo {
            hwnd: 1,
            hicon: 1,
            nim_add_ok: true,
            last_error: 0,
            shell_tray_found: true,
        })
    }
}

pub(crate) fn show_main_window_now() {
    #[cfg(windows)]
    unsafe {
        win_tray::show_main_window();
    }
}

pub struct TrayController {
    rx: Receiver<TrayEvent>,
    info: Arc<Mutex<TrayRegistrationInfo>>,
    toast: crate::toast::ToastDispatcher,
    #[cfg(windows)]
    hwnd: usize,
}

impl TrayController {
    pub fn poll(&self) -> Vec<TrayEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            out.push(ev);
        }
        out
    }

    pub fn info(&self) -> TrayRegistrationInfo {
        *self.info.lock().unwrap()
    }

    pub fn update_tooltip(&self, tip: &str) {
        #[cfg(windows)]
        win_tray::update_tooltip(self.hwnd, tip);
        #[cfg(not(windows))]
        let _ = tip;
    }

    pub fn notify_toast(&self, req: crate::toast::ToastRequest) {
        self.toast.send(req);
    }

    #[allow(dead_code)]
    pub fn notify_balloon(&self, title: &str, body: &str) {
        self.notify_toast(crate::toast::ToastRequest::info(title, body));
    }

    pub fn shutdown(&self) {
        #[cfg(windows)]
        win_tray::shutdown_tray_window(self.hwnd);
    }
}

pub fn start_tray(repaint_ctx: egui::Context) -> TrayController {
    let (tx, rx) = mpsc::channel();
    let info = Arc::new(Mutex::new(TrayRegistrationInfo::default()));
    let tx_toast = Mutex::new(tx.clone());
    let repaint_toast = repaint_ctx.clone();
    let on_activate = Arc::new(move |arg: String| {
        show_main_window_now();
        let ev = if arg == "update_all" {
            TrayEvent::UpdateAll
        } else {
            TrayEvent::OpenWindow
        };
        if let Ok(sender) = tx_toast.lock() {
            let _ = sender.send(ev);
        }
        repaint_toast.request_repaint();
    });

    #[cfg(windows)]
    {
        let hwnd = win_tray::spawn_tray_thread(tx, repaint_ctx, info.clone());
        let on_fallback = Arc::new(move |title: &str, body: &str| {
            win_tray::update_balloon(hwnd, title, body);
        });
        let toast = crate::toast::ToastDispatcher::start(
            crate::toast::TOAST_AUMID.to_string(),
            crate::model::APP_NAME.to_string(),
            crate::toast::default_icon_path(),
            on_activate,
            on_fallback,
        );
        TrayController {
            rx,
            info,
            toast,
            hwnd,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (tx, repaint_ctx);
        let on_fallback = Arc::new(|_title: &str, _body: &str| {});
        let toast = crate::toast::ToastDispatcher::start(
            crate::toast::TOAST_AUMID.to_string(),
            crate::model::APP_NAME.to_string(),
            None,
            on_activate,
            on_fallback,
        );
        TrayController { rx, info, toast }
    }
}

#[cfg(windows)]
mod win_tray {
    use super::{SingleInstanceGuard, SingleInstanceResult, TrayEvent, TrayRegistrationInfo};
    use crate::model::APP_NAME;
    use crate::startup::{append_log, is_windows_startup_enabled};
    use std::ptr;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{mpsc, Arc, Mutex, OnceLock};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD,
        NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const MUTEX_NAME: &str = "Local\\GantrySystemEditionSingleton";
    const TRAY_CLASS: &str = "GantrySystemEditionTrayClass";
    const WM_TRAY_CALLBACK: u32 = WM_APP + 52;
    const WM_WAKE_SHOW_WINDOW: u32 = WM_APP + 53;

    const CMD_OPEN: usize = 2001;
    const CMD_CHECK: usize = 2002;
    const CMD_UPDATE_ALL: usize = 2003;
    const CMD_TOGGLE_STARTUP: usize = 2004;
    const CMD_EXIT: usize = 2005;

    struct TrayCtx {
        tx: mpsc::Sender<TrayEvent>,
        repaint: egui::Context,
    }

    static TRAY_CTX: OnceLock<TrayCtx> = OnceLock::new();
    static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);
    static TRAY_ICON_HANDLE: Mutex<usize> = Mutex::new(0);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn copy_wide(dst: &mut [u16], s: &str) {
        let mut idx = 0usize;
        for u in s.encode_utf16() {
            if idx + 1 >= dst.len() {
                break;
            }
            dst[idx] = u;
            idx += 1;
        }
        if idx < dst.len() {
            dst[idx] = 0;
        }
    }

    unsafe fn load_tray_icon(hinst: isize) -> HICON {
        let cx = GetSystemMetrics(SM_CXSMICON).max(16);
        let cy = GetSystemMetrics(SM_CYSMICON).max(16);
        let mut hicon =
            LoadImageW(hinst, 1usize as *const u16, IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR) as HICON;
        if hicon == 0 {
            hicon =
                LoadImageW(hinst, 2usize as *const u16, IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR) as HICON;
        }
        if hicon == 0 {
            hicon = LoadIconW(0, IDI_APPLICATION);
        }
        hicon
    }

    unsafe fn add_tray_icon(hwnd: HWND, hicon: HICON) -> (bool, u32, bool) {
        let shell_tray = FindWindowW(wide("Shell_TrayWnd").as_ptr(), ptr::null());
        let shell_tray_found = shell_tray != 0;
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_CALLBACK;
        nid.hIcon = hicon;
        copy_wide(&mut nid.szTip, APP_NAME);

        for attempt in 0..3 {
            let ok = Shell_NotifyIconW(NIM_ADD, &nid) != 0;
            let err = GetLastError();
            if ok {
                append_log(&format!(
                    "NIM_ADD=OK attempt={} hwnd=0x{:x} hicon=0x{:x}",
                    attempt + 1,
                    hwnd as usize,
                    hicon as usize
                ));
                return (true, 0, shell_tray_found);
            }
            if !shell_tray_found {
                return (false, err, false);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        (false, GetLastError(), shell_tray_found)
    }

    unsafe fn delete_tray_icon(hwnd: HWND) {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        Shell_NotifyIconW(NIM_DELETE, &nid);
    }

    pub(super) unsafe fn show_main_window() {
        let title_w = wide(APP_NAME);
        let w = FindWindowW(ptr::null(), title_w.as_ptr());
        if w != 0 {
            ShowWindow(w, SW_SHOW);
            ShowWindow(w, SW_RESTORE);
            SetForegroundWindow(w);
        }
    }

    pub fn acquire_single_instance(wake_existing: bool) -> SingleInstanceResult {
        unsafe {
            let name = wide(MUTEX_NAME);
            let handle = CreateMutexW(ptr::null(), 0, name.as_ptr());
            let err = GetLastError();
            if handle != 0 && err == ERROR_ALREADY_EXISTS {
                if wake_existing {
                    let cls = wide(TRAY_CLASS);
                    let existing = FindWindowW(cls.as_ptr(), ptr::null());
                    if existing != 0 {
                        PostMessageW(existing, WM_WAKE_SHOW_WINDOW, 0, 0);
                    } else {
                        show_main_window();
                    }
                }
                CloseHandle(handle);
                return SingleInstanceResult::AlreadyRunning;
            }
            SingleInstanceResult::Primary(SingleInstanceGuard {
                handle: handle as usize,
            })
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let tb_msg = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
        if tb_msg != 0 && msg == tb_msg {
            let hicon = *TRAY_ICON_HANDLE.lock().unwrap() as HICON;
            if hicon != 0 {
                let _ = add_tray_icon(hwnd, hicon);
            }
            return 0;
        }

        match msg {
            WM_WAKE_SHOW_WINDOW => {
                show_main_window();
                if let Some(c) = TRAY_CTX.get() {
                    let _ = c.tx.send(TrayEvent::OpenWindow);
                    c.repaint.request_repaint();
                }
                0
            }
            WM_TRAY_CALLBACK => {
                let ev_code = (lparam as u32) & 0xFFFF;
                if ev_code == WM_LBUTTONUP || ev_code == WM_LBUTTONDBLCLK {
                    show_main_window();
                    if let Some(c) = TRAY_CTX.get() {
                        let _ = c.tx.send(TrayEvent::OpenWindow);
                        c.repaint.request_repaint();
                    }
                } else if ev_code == WM_RBUTTONUP || ev_code == WM_CONTEXTMENU {
                    let hmenu = CreatePopupMenu();
                    let open_w = wide(&format!("Open {APP_NAME}"));
                    let check_w = wide("Check for Updates");
                    let upd_w = wide("Update All Now");
                    let startup_w = wide("Start with Windows");
                    let exit_w = wide("Exit");
                    let startup_flags = MF_STRING
                        | if is_windows_startup_enabled() {
                            MF_CHECKED
                        } else {
                            MF_UNCHECKED
                        };
                    AppendMenuW(hmenu, MF_STRING, CMD_OPEN, open_w.as_ptr());
                    AppendMenuW(hmenu, MF_SEPARATOR, 0, ptr::null());
                    AppendMenuW(hmenu, MF_STRING, CMD_CHECK, check_w.as_ptr());
                    AppendMenuW(hmenu, MF_STRING, CMD_UPDATE_ALL, upd_w.as_ptr());
                    AppendMenuW(hmenu, MF_SEPARATOR, 0, ptr::null());
                    AppendMenuW(hmenu, startup_flags, CMD_TOGGLE_STARTUP, startup_w.as_ptr());
                    AppendMenuW(hmenu, MF_SEPARATOR, 0, ptr::null());
                    AppendMenuW(hmenu, MF_STRING, CMD_EXIT, exit_w.as_ptr());
                    let mut pt = POINT { x: 0, y: 0 };
                    GetCursorPos(&mut pt);
                    SetForegroundWindow(hwnd);
                    TrackPopupMenu(
                        hmenu,
                        TPM_BOTTOMALIGN | TPM_LEFTALIGN,
                        pt.x,
                        pt.y,
                        0,
                        hwnd,
                        ptr::null(),
                    );
                    PostMessageW(hwnd, WM_NULL, 0, 0);
                    DestroyMenu(hmenu);
                }
                0
            }
            WM_COMMAND => {
                let id = wparam & 0xFFFF;
                match id {
                    CMD_OPEN => {
                        show_main_window();
                        if let Some(c) = TRAY_CTX.get() {
                            let _ = c.tx.send(TrayEvent::OpenWindow);
                            c.repaint.request_repaint();
                        }
                    }
                    CMD_CHECK => {
                        if let Some(c) = TRAY_CTX.get() {
                            let _ = c.tx.send(TrayEvent::CheckUpdates);
                            c.repaint.request_repaint();
                        }
                    }
                    CMD_UPDATE_ALL => {
                        show_main_window();
                        if let Some(c) = TRAY_CTX.get() {
                            let _ = c.tx.send(TrayEvent::UpdateAll);
                            c.repaint.request_repaint();
                        }
                    }
                    CMD_TOGGLE_STARTUP => {
                        if let Some(c) = TRAY_CTX.get() {
                            let _ = c.tx.send(TrayEvent::ToggleWindowsStartup);
                            c.repaint.request_repaint();
                        }
                    }
                    CMD_EXIT => {
                        delete_tray_icon(hwnd);
                        if let Some(c) = TRAY_CTX.get() {
                            let _ = c.tx.send(TrayEvent::ExitApp);
                            c.repaint.request_repaint();
                        }
                        DestroyWindow(hwnd);
                    }
                    _ => {}
                }
                0
            }
            WM_CLOSE => {
                delete_tray_icon(hwnd);
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                delete_tray_icon(hwnd);
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe fn register_tray_class(hinst: isize, hicon: HICON) {
        let class_name = wide(TRAY_CLASS);
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: hicon,
            hCursor: 0,
            hbrBackground: 0,
            lpszMenuName: ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);
    }

    pub fn spawn_tray_thread(
        tx: mpsc::Sender<TrayEvent>,
        repaint: egui::Context,
        info_out: Arc<Mutex<TrayRegistrationInfo>>,
    ) -> usize {
        let _ = TRAY_CTX.set(TrayCtx { tx, repaint });
        let (hwnd_tx, hwnd_rx) = mpsc::channel::<usize>();

        std::thread::spawn(move || unsafe {
            let hinst = GetModuleHandleW(ptr::null());
            let hicon = load_tray_icon(hinst);
            *TRAY_ICON_HANDLE.lock().unwrap() = hicon as usize;
            let tb = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
            TASKBAR_CREATED_MSG.store(tb, Ordering::Relaxed);

            register_tray_class(hinst, hicon);
            let class_name = wide(TRAY_CLASS);
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                hinst,
                ptr::null(),
            );
            if hwnd == 0 {
                let err = GetLastError();
                *info_out.lock().unwrap() = TrayRegistrationInfo {
                    hwnd: 0,
                    hicon: hicon as usize,
                    nim_add_ok: false,
                    last_error: err,
                    shell_tray_found: false,
                };
                let _ = hwnd_tx.send(0);
                return;
            }

            let (ok, err, shell_tray_found) = add_tray_icon(hwnd, hicon);
            *info_out.lock().unwrap() = TrayRegistrationInfo {
                hwnd: hwnd as usize,
                hicon: hicon as usize,
                nim_add_ok: ok,
                last_error: err,
                shell_tray_found,
            };
            let _ = hwnd_tx.send(hwnd as usize);

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, 0, 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });

        hwnd_rx.recv().unwrap_or(0)
    }

    pub fn verify_tray_registration() -> Result<TrayRegistrationInfo, String> {
        unsafe {
            let hinst = GetModuleHandleW(ptr::null());
            let hicon = load_tray_icon(hinst);
            if hicon == 0 {
                return Err("LoadImageW/LoadIconW returned NULL icon handle".into());
            }
            register_tray_class(hinst, hicon);
            let class_name = wide(TRAY_CLASS);
            let title_w = wide(&format!("{TRAY_CLASS}Verify"));
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                title_w.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                hinst,
                ptr::null(),
            );
            if hwnd == 0 {
                return Err(format!("CreateWindowExW failed (err={})", GetLastError()));
            }
            let (ok, err, shell_tray_found) = add_tray_icon(hwnd, hicon);
            delete_tray_icon(hwnd);
            DestroyWindow(hwnd);
            let info = TrayRegistrationInfo {
                hwnd: hwnd as usize,
                hicon: hicon as usize,
                nim_add_ok: ok,
                last_error: err,
                shell_tray_found,
            };
            if shell_tray_found && !ok {
                return Err(format!("Shell_NotifyIconW(NIM_ADD) failed (err={err})"));
            }
            Ok(info)
        }
    }

    pub fn shutdown_tray_window(hwnd_val: usize) {
        if hwnd_val == 0 {
            return;
        }
        unsafe {
            let hwnd = hwnd_val as HWND;
            delete_tray_icon(hwnd);
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    }

    pub fn update_tooltip(hwnd_val: usize, tip: &str) {
        if hwnd_val == 0 {
            return;
        }
        unsafe {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd_val as HWND;
            nid.uID = 1;
            nid.uFlags = NIF_TIP;
            copy_wide(&mut nid.szTip, tip);
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn update_balloon(hwnd_val: usize, title: &str, body: &str) {
        if hwnd_val == 0 {
            return;
        }
        unsafe {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd_val as HWND;
            nid.uID = 1;
            nid.uFlags = NIF_INFO | NIF_TIP;
            nid.dwInfoFlags = NIIF_INFO;
            copy_wide(&mut nid.szTip, &format!("{APP_NAME} - {title}"));
            copy_wide(&mut nid.szInfoTitle, title);
            copy_wide(&mut nid.szInfo, body);
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }
}
