use crate::model::{data_dir, APP_NAME};
use crate::startup::append_log;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Arc;

pub const TOAST_AUMID: &str = "Sworrl.GantrySystemEdition";
const ICON_256_PNG: &[u8] = include_bytes!("../assets/gantry-system-256.png");

#[derive(Debug, Clone)]
pub struct ToastAction {
    pub label: String,
    pub arguments: String,
}

#[derive(Debug, Clone)]
pub struct ToastRequest {
    pub title: String,
    pub body: String,
    pub attribution: Option<String>,
    pub launch_args: String,
    pub actions: Vec<ToastAction>,
    pub tag: Option<String>,
    pub group: Option<String>,
    pub silent: bool,
}

impl ToastRequest {
    pub fn info(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            attribution: None,
            launch_args: "open".to_string(),
            actions: Vec::new(),
            tag: None,
            group: None,
            silent: false,
        }
    }

    pub fn with_attribution(mut self, attr: impl Into<String>) -> Self {
        self.attribution = Some(attr.into());
        self
    }

    pub fn with_action(mut self, label: impl Into<String>, arguments: impl Into<String>) -> Self {
        self.actions.push(ToastAction {
            label: label.into(),
            arguments: arguments.into(),
        });
        self
    }

    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tag = Some(tag.into());
        self
    }

    pub fn with_group(mut self, group: impl Into<String>) -> Self {
        self.group = Some(group.into());
        self
    }

    pub fn with_silent(mut self, silent: bool) -> Self {
        self.silent = silent;
        self
    }
}

pub fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn build_toast_xml(req: &ToastRequest, icon_path: Option<&Path>) -> String {
    let launch = xml_escape(&req.launch_args);
    let mut xml = format!(
        "<toast launch=\"{launch}\"><visual><binding template=\"ToastGeneric\">"
    );

    if let Some(p) = icon_path {
        let normalized = p.to_string_lossy().replace('\\', "/");
        let uri = if normalized.starts_with('/') {
            format!("file://{normalized}")
        } else {
            format!("file:///{normalized}")
        };
        xml.push_str(&format!(
            "<image placement=\"appLogoOverride\" hint-crop=\"none\" src=\"{}\"/>",
            xml_escape(&uri)
        ));
    }

    xml.push_str(&format!("<text>{}</text>", xml_escape(&req.title)));
    xml.push_str(&format!("<text>{}</text>", xml_escape(&req.body)));

    if let Some(attr) = &req.attribution {
        xml.push_str(&format!(
            "<text placement=\"attribution\">{}</text>",
            xml_escape(attr)
        ));
    }

    xml.push_str("</binding></visual>");

    if !req.actions.is_empty() {
        xml.push_str("<actions>");
        for act in &req.actions {
            xml.push_str(&format!(
                "<action content=\"{}\" arguments=\"{}\" activationType=\"foreground\"/>",
                xml_escape(&act.label),
                xml_escape(&act.arguments)
            ));
        }
        xml.push_str("</actions>");
    }

    if req.silent {
        xml.push_str("<audio silent=\"true\"/>");
    }

    xml.push_str("</toast>");
    xml
}

pub fn ensure_toast_icon(dir: &Path, png_bytes: &[u8]) -> Option<PathBuf> {
    if std::fs::create_dir_all(dir).is_err() {
        return None;
    }
    let path = dir.join("toast-icon.png");
    let needs_write = match std::fs::metadata(&path) {
        Ok(meta) => meta.len() != png_bytes.len() as u64,
        Err(_) => true,
    };
    if needs_write && std::fs::write(&path, png_bytes).is_err() {
        return None;
    }
    Some(path)
}

#[cfg(windows)]
fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn wide_bytes_null(s: &str) -> Vec<u8> {
    let w = to_wide_null(s);
    let mut bytes = Vec::with_capacity(w.len() * 2);
    for u in w {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    bytes
}

#[cfg(windows)]
pub fn register_app_aumid(
    aumid: &str,
    display_name: &str,
    icon_path: Option<&Path>,
) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE,
        REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
    };
    use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

    let aumid_w = to_wide_null(aumid);
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(PCWSTR(aumid_w.as_ptr()));
    }

    let subkey = format!("Software\\Classes\\AppUserModelId\\{aumid}");
    let subkey_w = to_wide_null(&subkey);
    let mut hkey = HKEY::default();

    let create_err = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
    };
    if create_err.0 != 0 {
        return Err(format!(
            "RegCreateKeyExW failed for {subkey} (win32={})",
            create_err.0
        ));
    }

    let set_sz = |name: &str, val: &str| -> Result<(), String> {
        let name_w = to_wide_null(name);
        let data = wide_bytes_null(val);
        let err = unsafe {
            RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), None, REG_SZ, Some(&data))
        };
        if err.0 != 0 {
            Err(format!("RegSetValueExW({name}) failed (win32={})", err.0))
        } else {
            Ok(())
        }
    };

    let set_dword = |name: &str, val: u32| -> Result<(), String> {
        let name_w = to_wide_null(name);
        let data = val.to_le_bytes();
        let err = unsafe {
            RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), None, REG_DWORD, Some(&data))
        };
        if err.0 != 0 {
            Err(format!("RegSetValueExW({name}) failed (win32={})", err.0))
        } else {
            Ok(())
        }
    };

    let res = (|| {
        set_sz("DisplayName", display_name)?;
        set_sz("IconBackgroundColor", "FF0D0E11")?;
        set_dword("ShowInSettings", 1)?;
        if let Some(p) = icon_path {
            set_sz("IconUri", &p.to_string_lossy())?;
        }
        Ok(())
    })();

    unsafe {
        let _ = RegCloseKey(hkey);
    }

    res
}

#[cfg(not(windows))]
pub fn register_app_aumid(
    _aumid: &str,
    _display_name: &str,
    _icon_path: Option<&Path>,
) -> Result<(), String> {
    Ok(())
}

pub fn register_process_aumid() {
    let icon_path = ensure_toast_icon(&data_dir(), ICON_256_PNG);
    if let Err(e) = register_app_aumid(TOAST_AUMID, APP_NAME, icon_path.as_deref()) {
        append_log(&format!("Toast AUMID registration failed: {e}"));
    }
}

pub struct ToastDispatcher {
    tx: mpsc::Sender<ToastRequest>,
}

impl ToastDispatcher {
    pub fn start(
        aumid: String,
        display_name: String,
        icon_path: Option<PathBuf>,
        on_activate: Arc<dyn Fn(String) + Send + Sync>,
        on_fallback: Arc<dyn Fn(&str, &str) + Send + Sync>,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<ToastRequest>();

        #[cfg(windows)]
        {
            let _ = std::thread::Builder::new()
                .name("gantry-toast-winrt".to_string())
                .spawn(move || {
                    winrt_toast_loop(aumid, display_name, icon_path, rx, on_activate, on_fallback);
                });
        }
        #[cfg(not(windows))]
        {
            let _ = (aumid, display_name, icon_path, rx, on_activate, on_fallback);
        }

        Self { tx }
    }

    pub fn send(&self, req: ToastRequest) {
        let _ = self.tx.send(req);
    }
}

#[cfg(windows)]
fn create_and_show_toast(
    notifier: &windows::UI::Notifications::ToastNotifier,
    req: &ToastRequest,
    icon_path: Option<&Path>,
    on_activate: Option<Arc<dyn Fn(String) + Send + Sync>>,
) -> Result<windows::UI::Notifications::ToastNotification, String> {
    use windows::core::{IInspectable, Interface, HSTRING};
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{ToastActivatedEventArgs, ToastNotification};

    let xml = build_toast_xml(req, icon_path);
    let doc = XmlDocument::new().map_err(|e| format!("XmlDocument::new: {e}"))?;
    doc.LoadXml(&HSTRING::from(xml.as_str()))
        .map_err(|e| format!("XmlDocument::LoadXml: {e}"))?;

    let toast = ToastNotification::CreateToastNotification(&doc)
        .map_err(|e| format!("CreateToastNotification: {e}"))?;

    if let Some(tag) = &req.tag {
        let _ = toast.SetTag(&HSTRING::from(tag.as_str()));
    }
    if let Some(group) = &req.group {
        let _ = toast.SetGroup(&HSTRING::from(group.as_str()));
    }

    if let Some(cb) = on_activate {
        let handler = TypedEventHandler::<ToastNotification, IInspectable>::new(
            move |_sender, args| {
                let mut arg_str = String::from("open");
                if let Some(insp) = args.as_ref() {
                    if let Ok(ev) = insp.cast::<ToastActivatedEventArgs>() {
                        if let Ok(raw) = ev.Arguments() {
                            let s = raw.to_string();
                            if !s.is_empty() {
                                arg_str = s;
                            }
                        }
                    }
                }
                cb(arg_str);
                Ok(())
            },
        );
        let _ = toast.Activated(&handler);
    }

    notifier
        .Show(&toast)
        .map_err(|e| format!("ToastNotifier::Show: {e}"))?;
    Ok(toast)
}

#[cfg(windows)]
fn winrt_toast_loop(
    aumid: String,
    display_name: String,
    icon_path: Option<PathBuf>,
    rx: mpsc::Receiver<ToastRequest>,
    on_activate: Arc<dyn Fn(String) + Send + Sync>,
    on_fallback: Arc<dyn Fn(&str, &str) + Send + Sync>,
) {
    use std::collections::VecDeque;
    use windows::core::HSTRING;
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }

    if let Err(e) = register_app_aumid(&aumid, &display_name, icon_path.as_deref()) {
        append_log(&format!("Toast AUMID registration error: {e}"));
    }

    let mut cached_notifier =
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(aumid.as_str())).ok();
    let mut live_toasts: VecDeque<ToastNotification> = VecDeque::with_capacity(16);

    while let Ok(req) = rx.recv() {
        if cached_notifier.is_none() {
            cached_notifier =
                ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(aumid.as_str()))
                    .ok();
        }
        let Some(notifier) = cached_notifier.as_ref() else {
            append_log("Toast failed: CreateToastNotifierWithId returned error; using tray balloon fallback");
            on_fallback(&req.title, &req.body);
            continue;
        };

        match create_and_show_toast(
            notifier,
            &req,
            icon_path.as_deref(),
            Some(on_activate.clone()),
        ) {
            Ok(toast) => {
                live_toasts.push_back(toast);
                while live_toasts.len() > 16 {
                    live_toasts.pop_front();
                }
            }
            Err(e) => {
                append_log(&format!("Native toast error: {e}; using tray balloon fallback"));
                on_fallback(&req.title, &req.body);
            }
        }
    }
}

pub fn default_icon_path() -> Option<PathBuf> {
    ensure_toast_icon(&data_dir(), ICON_256_PNG)
}

pub fn send_toast_sync(req: &ToastRequest) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::core::HSTRING;
        use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
        use windows::UI::Notifications::ToastNotificationManager;

        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }

        let icon_path = default_icon_path();
        register_app_aumid(TOAST_AUMID, APP_NAME, icon_path.as_deref())?;

        let notifier =
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(TOAST_AUMID))
                .map_err(|e| format!("CreateToastNotifierWithId: {e}"))?;
        let _toast = create_and_show_toast(&notifier, req, icon_path.as_deref(), None)?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = req;
        Err("Windows toast notifications are only supported on Windows.".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn xml_escape_handles_reserved_chars() {
        assert_eq!(
            xml_escape("A & B <C> \"D\" 'E'"),
            "A &amp; B &lt;C&gt; &quot;D&quot; &apos;E&apos;"
        );
    }

    #[test]
    fn build_toast_xml_full_payload() {
        let req = ToastRequest::info("2 Updates Ready", "Node.js & Git <latest>")
            .with_attribution("Gantry: System Edition")
            .with_action("Open", "open")
            .with_action("Update All", "update_all")
            .with_silent(true);

        let xml = build_toast_xml(&req, Some(Path::new(r"C:\Users\Test\toast-icon.png")));
        assert!(xml.contains("template=\"ToastGeneric\""));
        assert!(xml.contains("src=\"file:///C:/Users/Test/toast-icon.png\""));
        assert!(xml.contains("<text>2 Updates Ready</text>"));
        assert!(xml.contains("<text>Node.js &amp; Git &lt;latest&gt;</text>"));
        assert!(xml.contains("<text placement=\"attribution\">Gantry: System Edition</text>"));
        assert!(xml.contains(
            "<action content=\"Open\" arguments=\"open\" activationType=\"foreground\"/>"
        ));
        assert!(xml.contains(
            "<action content=\"Update All\" arguments=\"update_all\" activationType=\"foreground\"/>"
        ));
        assert!(xml.contains("<audio silent=\"true\"/>"));
    }
}
