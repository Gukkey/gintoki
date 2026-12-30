mod auth;
mod config;
mod discord_cache;
mod icons;
mod storage;
mod sync;
mod text_input;

use crate::auth::{
    AuthExpiredError, AuthStore, DevicePoll, DeviceStart, OAuthTokens, RefractAuth, device_poll,
    device_start, pkce_login_blocking, redirect_uri,
};
use crate::config::Config;
use crate::discord_cache::{DiscordCache, DiscordGame, MatchVia, ProcessMatch, fetch_games};
use crate::storage::{GameMeta, GameRule, GameSummary, SessionLog, Storage};
use crate::sync::refract::{LibraryGame, RefractTarget};
use crate::sync::{GameContext, LibraryLookup, SyncTarget};
use crate::text_input::TextInput;
use gpui::*;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};
use sysinfo::System;

const LOGO_BYTES: &[u8] = include_bytes!("../assets/gintoki_logo.png");

/// Palette: obsidian-slate neutral surfaces paired with silver-ice blue
/// echoing the Gintoki mark, with restrained semantic status tones.
mod theme {
    pub const BG_BASE: u32 = 0x0e1116;
    pub const BG_SURFACE: u32 = 0x141820;
    pub const BG_RAISED: u32 = 0x1b202a;
    pub const BG_HOVER: u32 = 0x222936;
    pub const BG_SELECTED: u32 = 0x1d2736;

    pub const BORDER_SUBTLE: u32 = 0x232a37;
    pub const BORDER_STRONG: u32 = 0x333e52;

    pub const TEXT_PRIMARY: u32 = 0xeef2f7;
    pub const TEXT_SECONDARY: u32 = 0x9aa6b8;
    pub const TEXT_MUTED: u32 = 0x748196;

    pub const ACCENT: u32 = 0x8cc5f8;
    pub const ACCENT_HOVER: u32 = 0xb0d8fc;
    pub const ACCENT_INK: u32 = 0x0a1018;
    pub const ACCENT_TINT: u32 = 0x18283b;

    pub const LIVE: u32 = 0x4ade80;
    pub const LIVE_BG: u32 = 0x132b20;

    pub const PAUSED: u32 = 0xf5b74c;
    pub const PAUSED_BG: u32 = 0x2d2312;

    pub const DANGER: u32 = 0xef6b73;
    pub const DANGER_BG: u32 = 0x2e171b;
}

/// Crisp 24x24 Lucide-style monochrome SVG icons rendered via GPUI's `svg().data(...)`.
mod ui_icons {
    pub const SETTINGS: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.6.85 1 1.51 1H21a2 2 0 1 1 0 4h-.09c-.66 0-1.25.4-1.51 1z"/></svg>"##;
    pub const BACK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M19 12H5"/><path d="m12 19-7-7 7-7"/></svg>"##;
    pub const PLUS: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5v14"/><path d="M5 12h14"/></svg>"##;
    pub const CLOSE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6 6 18"/><path d="m6 6 12 12"/></svg>"##;
    pub const PAUSE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="#000000"><rect x="6" y="4" width="4" height="16" rx="1.2"/><rect x="14" y="4" width="4" height="16" rx="1.2"/></svg>"##;
    pub const PLAY: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="#000000"><path d="M7 4.7a1 1 0 0 1 1.5-.86l11 6.3a1 1 0 0 1 0 1.72l-11 6.3A1 1 0 0 1 7 17.3V4.7z"/></svg>"##;
    pub const STOP: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="#000000"><rect x="6" y="6" width="12" height="12" rx="2"/></svg>"##;
    pub const LIST: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 6h11"/><path d="M9 12h11"/><path d="M9 18h11"/><circle cx="4.5" cy="6" r="1" fill="#000000"/><circle cx="4.5" cy="12" r="1" fill="#000000"/><circle cx="4.5" cy="18" r="1" fill="#000000"/></svg>"##;
    pub const CHEVRON_RIGHT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m9 18 6-6-6-6"/></svg>"##;
    pub const CLOCK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg>"##;
    pub const TRASH: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M8 6V4a1 1 0 0 1 1-1h6a1 1 0 0 1 1 1v2"/><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"/></svg>"##;
    pub const FOLDER: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z"/></svg>"##;
    pub const REFRESH: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12a9 9 0 1 1-2.64-6.36"/><path d="M21 3v6h-6"/></svg>"##;
    pub const DOWNLOAD: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><path d="m7 10 5 5 5-5"/><path d="M12 15V3"/></svg>"##;
    pub const MINUS: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12h14"/></svg>"##;
    pub const GAMEPAD: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><line x1="6" x2="10" y1="12" y2="12"/><line x1="8" x2="8" y1="10" y2="14"/><circle cx="15" cy="13" r=".8" fill="#000000"/><circle cx="17.5" cy="11" r=".8" fill="#000000"/><rect x="2" y="6" width="20" height="12" rx="5"/></svg>"##;
    pub const SEARCH: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>"##;
}

#[cfg(windows)]
mod winmenu {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::UI::Shell::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const SETTINGS_CMD: usize = 0x0010;
    const SHOW_CMD: usize = 0x0020;
    const QUIT_CMD: usize = 0x0021;
    const WM_TRAYICON: u32 = WM_USER + 1;
    const TRAY_UID: u32 = 1;
    static SETTINGS_REQUESTED: AtomicBool = AtomicBool::new(false);
    static QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);
    static OLD_PROC: AtomicIsize = AtomicIsize::new(0);
    static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);

    unsafe fn ensure_settings_item(hwnd: HWND) {
        let menu = unsafe { GetSystemMenu(hwnd, 0) };
        if menu.is_null() {
            return;
        }
        let count = unsafe { GetMenuItemCount(menu) };
        let mut found = false;
        for i in 0..count {
            if unsafe { GetMenuItemID(menu, i) } as usize == SETTINGS_CMD {
                found = true;
                break;
            }
        }
        if !found {
            let text: Vec<u16> = "Settings"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            unsafe {
                InsertMenuW(
                    menu,
                    0,
                    MF_BYPOSITION | MF_STRING,
                    SETTINGS_CMD,
                    text.as_ptr(),
                );
                InsertMenuW(menu, 1, MF_BYPOSITION | MF_SEPARATOR, 0, std::ptr::null());
            }
        }
    }

    unsafe extern "system" fn subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_SYSCOMMAND && (wparam & 0xFFF0) == SETTINGS_CMD {
            SETTINGS_REQUESTED.store(true, Ordering::SeqCst);
            return 0;
        }
        if msg == WM_CLOSE {
            unsafe { ShowWindow(hwnd, SW_HIDE) };
            return 0;
        }
        if msg == WM_TRAYICON {
            match lparam as u32 {
                WM_LBUTTONDBLCLK | WM_LBUTTONUP => unsafe {
                    ShowWindow(hwnd, SW_SHOW);
                    ShowWindow(hwnd, SW_RESTORE);
                    SetForegroundWindow(hwnd);
                },
                WM_RBUTTONUP => unsafe {
                    let menu = CreatePopupMenu();
                    if !menu.is_null() {
                        let show_text: Vec<u16> =
                            "Show\0".encode_utf16().collect();
                        let quit_text: Vec<u16> = "Quit\0".encode_utf16().collect();
                        AppendMenuW(menu, MF_STRING, SHOW_CMD, show_text.as_ptr());
                        AppendMenuW(menu, MF_STRING, QUIT_CMD, quit_text.as_ptr());
                        let mut pt = POINT { x: 0, y: 0 };
                        GetCursorPos(&mut pt);
                        SetForegroundWindow(hwnd);
                        let cmd = TrackPopupMenu(
                            menu,
                            TPM_RETURNCMD | TPM_NONOTIFY,
                            pt.x,
                            pt.y,
                            0,
                            hwnd,
                            std::ptr::null(),
                        );
                        DestroyMenu(menu);
                        match cmd as usize {
                            SHOW_CMD => {
                                ShowWindow(hwnd, SW_SHOW);
                                ShowWindow(hwnd, SW_RESTORE);
                                SetForegroundWindow(hwnd);
                            }
                            QUIT_CMD => {
                                let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
                                nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                                nid.hWnd = hwnd;
                                nid.uID = TRAY_UID;
                                Shell_NotifyIconW(NIM_DELETE, &nid);
                                QUIT_REQUESTED.store(true, Ordering::SeqCst);
                            }
                            _ => {}
                        }
                    }
                },
                _ => {}
            }
            return 0;
        }
        if msg == WM_INITMENU {
            let old = OLD_PROC.load(Ordering::SeqCst);
            let res = if old != 0 {
                let f: WNDPROC = unsafe { std::mem::transmute::<isize, WNDPROC>(old) };
                unsafe { CallWindowProcW(f, hwnd, msg, wparam, lparam) }
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            };
            unsafe { ensure_settings_item(hwnd) };
            return res;
        }
        if msg == WM_DESTROY {
            let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = TRAY_UID;
            unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
        }
        let old = OLD_PROC.load(Ordering::SeqCst);
        if old != 0 {
            let f: WNDPROC = unsafe { std::mem::transmute::<isize, WNDPROC>(old) };
            return unsafe { CallWindowProcW(f, hwnd, msg, wparam, lparam) };
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    pub fn install_from_window(window: &gpui::Window) {
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::Win32(win32) = handle.as_raw() else {
            return;
        };
        let hwnd = win32.hwnd.get() as HWND;
        unsafe {
            ensure_settings_item(hwnd);
            let old = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, subclass_proc as *const () as isize);
            if old != 0 {
                OLD_PROC.store(old, Ordering::SeqCst);
            }
            // Tray icon from embedded logo PNG
            let mut hicon = crate::icons::create_tray_icon_from_png(crate::LOGO_BYTES);
            if hicon.is_null() {
                hicon = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
            }
            // Tray icon
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = TRAY_UID;
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = WM_TRAYICON;
            nid.hIcon = hicon;
            let tip = "Gintoki\0".encode_utf16().collect::<Vec<u16>>();
            for (i, c) in tip.iter().enumerate() {
                if i < nid.szTip.len() {
                    nid.szTip[i] = *c;
                }
            }
            Shell_NotifyIconW(NIM_ADD, &nid);
        }
        MAIN_HWND.store(hwnd as isize, Ordering::SeqCst);
        let _ = crate::icons::set_window_icon_from_png(win32.hwnd.get(), crate::LOGO_BYTES);
    }

    pub fn take_settings_request() -> bool {
        SETTINGS_REQUESTED.swap(false, Ordering::SeqCst)
    }

    pub fn take_quit_request() -> bool {
        QUIT_REQUESTED.swap(false, Ordering::SeqCst)
    }
}

#[derive(Debug, Clone)]
struct ActiveGame {
    session_id: i64,
    game_key: String,
    name: String,
    steam_ids: Vec<String>,
    refract_id: Option<String>,
    exe_path: Option<String>,
    accumulated_secs: u64,
    last_tick: Instant,
    paused: bool,
}

impl ActiveGame {
    fn live_secs(&self) -> u64 {
        if self.paused {
            self.accumulated_secs
        } else {
            self.accumulated_secs + self.last_tick.elapsed().as_secs()
        }
    }
}

#[derive(Clone)]
struct MatchInfo {
    id: String,
    name: String,
    steam_ids: Vec<String>,
    refract_id: Option<String>,
    exe_path: Option<String>,
    reason: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Home,
    Settings,
    AddGame,
}

struct DevicePending {
    device_code: String,
    user_code: String,
    verification_uri: String,
    interval: u64,
    next_poll: Instant,
    expires_at: Instant,
    client_id: String,
}

enum AddGameOutcome {
    Cancelled,
    Picked {
        folder: String,
        exe_path: Option<String>,
        result: Result<Vec<LibraryGame>, String>,
    },
}

struct SyncRequest {
    session_id: i64,
    game_key: String,
    game_name: String,
    minutes: u32,
    refract_id: Option<String>,
    steam_ids: Vec<String>,
}

struct SyncResult {
    session_id: i64,
    target: String,
    success: bool,
    auth_expired: bool,
    message: String,
}

struct TooltipText {
    text: SharedString,
}

impl Render for TooltipText {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(rgb(theme::BG_RAISED))
            .border_1()
            .border_color(rgb(theme::BORDER_STRONG))
            .text_xs()
            .text_color(rgb(theme::TEXT_PRIMARY))
            .child(self.text.clone())
    }
}

fn tooltip_view(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_window, cx| {
        let t = text.clone();
        cx.new(move |_| TooltipText { text: t }).into()
    }
}

struct AppModel {
    config: Config,
    cache: DiscordCache,
    storage: Storage,
    auth: RefractAuth,
    has_auth: bool,
    signed_in: String,
    client_id: String,
    loopback_port: u16,
    login_status: String,

    view: ViewMode,
    active: Option<ActiveGame>,
    /// When the user explicitly clicks Stop & Save, suppress auto-restarting
    /// tracking for that game while its process remains open.
    suppressed_game_key: Option<String>,
    suppressed_game_name: Option<String>,
    last_matched: Option<MatchInfo>,

    summaries: Vec<GameSummary>,
    selected_game: Option<GameSummary>,
    selected_logs: Vec<SessionLog>,

    rules: Vec<GameRule>,
    add_folder: String,
    add_exe: Option<String>,
    library_games: Vec<LibraryGame>,
    add_status: String,
    export_status: String,
    /// Brief user-facing notice shown subtly when an action/sync completes or errors.
    notice: Option<(String, bool)>,
    notice_open_settings: bool,
    last_seen: String,

    pkce_rx: Option<Receiver<anyhow::Result<OAuthTokens>>>,
    device: Option<DevicePending>,
    device_rx: Option<Receiver<anyhow::Result<DeviceStart>>>,
    add_rx: Option<Receiver<AddGameOutcome>>,
    refresh_rx: Option<Receiver<anyhow::Result<Vec<DiscordGame>>>>,

    sync_tx: Sender<SyncRequest>,
    sync_rx: Receiver<SyncResult>,
    icon_cache: std::collections::HashMap<String, Option<PathBuf>>,
    cover_cache: std::collections::HashMap<String, Option<PathBuf>>,
    meta_tx: Sender<GameMetaUpdate>,
    meta_rx: Receiver<GameMetaUpdate>,
}

struct GameMetaUpdate {
    game_key: String,
    refract_id: Option<String>,
    rmdb_id: Option<String>,
    discord_icon_hash: Option<String>,
    steam_id: Option<String>,
}

impl AppModel {
    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Runtime::new().unwrap()
    }

    fn new(
        sync_tx: Sender<SyncRequest>,
        sync_rx: Receiver<SyncResult>,
        meta_tx: Sender<GameMetaUpdate>,
        meta_rx: Receiver<GameMetaUpdate>,
    ) -> Self {
        let mut config = Config::load();
        let mut cache = DiscordCache::load();
        let storage = Storage::open().expect("storage");
        if cache.should_refresh(&config) {
            let rt = Self::rt();
            let _ = rt.block_on(cache.refresh(&mut config));
        }
        let mut store = AuthStore::load();
        if !store.has_credentials() {
            if let Some(k) = config.refract_key.clone() {
                if !k.is_empty() {
                    store.personal_key = Some(k);
                    store.save().ok();
                }
            }
        }
        config.refract_key = None;
        config.save().ok();

        let has_auth = store.has_credentials();
        let signed_in = store.signed_in_summary();
        let client_id = store.client_id.clone().unwrap_or_default();
        let loopback_port = store.loopback_port.max(1024);

        let mut model = Self {
            config,
            cache,
            storage,
            auth: RefractAuth::new(store),
            has_auth,
            signed_in,
            client_id,
            loopback_port,
            login_status: String::new(),
            view: ViewMode::Home,
            active: None,
            suppressed_game_key: None,
            suppressed_game_name: None,
            last_matched: None,
            summaries: Vec::new(),
            selected_game: None,
            selected_logs: Vec::new(),
            rules: Vec::new(),
            add_folder: String::new(),
            add_exe: None,
            library_games: Vec::new(),
            add_status: String::new(),
            export_status: String::new(),
            notice: None,
            notice_open_settings: false,
            last_seen: String::new(),
            pkce_rx: None,
            device: None,
            device_rx: None,
            add_rx: None,
            refresh_rx: None,
            sync_tx,
            sync_rx,
            icon_cache: std::collections::HashMap::new(),
            cover_cache: std::collections::HashMap::new(),
            meta_tx,
            meta_rx,
        };
        model.reload_rules();
        model.reload_summaries();
        model.resume_open_session();
        model.queue_pending_syncs();
        model.seed_discord_meta();
        model
    }

    fn seed_discord_meta(&mut self) {
        // Ensure Discord icon hashes / steam ids are available for known games.
        for s in &self.summaries {
            let dg = self
                .cache
                .game_by_id(&s.key)
                .or_else(|| self.cache.game_by_title(&s.name));
            if let Some(g) = dg {
                let meta = GameMeta {
                    game_key: s.key.clone(),
                    refract_id: s.refract_id.clone(),
                    rmdb_id: s.rmdb_id.clone(),
                    discord_icon_hash: g.icon_hash.clone(),
                    steam_id: g.steam_ids.first().cloned(),
                };
                let _ = self.storage.upsert_game_meta(&meta);
            }
        }
    }

    fn set_notice(&mut self, msg: impl Into<String>, is_error: bool) {
        self.notice = Some((msg.into(), is_error));
        self.notice_open_settings = false;
    }

    fn set_auth_expired_notice(&mut self, msg: impl Into<String>) {
        self.notice = Some((msg.into(), true));
        self.notice_open_settings = true;
    }

    fn reload_rules(&mut self) {
        self.rules = self.storage.list_rules().unwrap_or_default();
    }

    fn reload_summaries(&mut self) {
        self.summaries = self.storage.game_summaries().unwrap_or_default();
        if let Some(ref sel) = self.selected_game {
            if let Some(updated) = self.summaries.iter().find(|s| s.key == sel.key) {
                self.selected_game = Some(updated.clone());
                self.selected_logs = self
                    .storage
                    .sessions_for_game(&updated.key, &updated.name)
                    .unwrap_or_default();
            } else {
                self.selected_game = None;
                self.selected_logs.clear();
            }
        }
    }

    fn select_game_by_key(&mut self, key: &str, toggle: bool) {
        if toggle && self.selected_game.as_ref().is_some_and(|s| s.key == key) {
            self.selected_game = None;
            self.selected_logs.clear();
            return;
        }
        if let Some(g) = self.summaries.iter().find(|s| s.key == key) {
            self.selected_logs = self
                .storage
                .sessions_for_game(&g.key, &g.name)
                .unwrap_or_default();
            self.selected_game = Some(g.clone());
        }
    }

    fn resume_open_session(&mut self) {
        if let Ok(Some(open)) = self.storage.open_session() {
            let name = open.game_name.clone();
            let paused = open.paused;
            self.active = Some(ActiveGame {
                session_id: open.id,
                game_key: open.game_key,
                name: open.game_name,
                steam_ids: Vec::new(),
                refract_id: open.refract_id,
                exe_path: open.exe_path,
                accumulated_secs: open.seconds.max(0) as u64,
                last_tick: Instant::now(),
                paused,
            });
            if paused {
                self.set_notice(format!("{} is paused", name), false);
            } else {
                self.set_notice(format!("Resumed tracking {}", name), false);
            }
        }
    }

    fn queue_pending_syncs(&mut self) {
        if !self.has_auth {
            return;
        }
        if let Ok(pending) = self.storage.pending_syncs(&|_key| Vec::new()) {
            for p in pending {
                if !p.synced_targets.split(',').any(|t| t == "refract") {
                    let _ = self.sync_tx.send(SyncRequest {
                        session_id: p.session_id,
                        game_key: p.game_key,
                        game_name: p.game_name,
                        minutes: p.minutes as u32,
                        refract_id: p.refract_id,
                        steam_ids: p.steam_ids,
                    });
                }
            }
        }
    }

    fn match_process(&self, name: &str, path: Option<&str>) -> Option<Result<MatchInfo, String>> {
        if let Some(p) = path {
            let pn = p.replace('/', "\\").to_lowercase();
            let mut best: Option<&GameRule> = None;
            for r in &self.rules {
                let folder = r.folder.replace('/', "\\").to_lowercase();
                let folder = folder.trim_end_matches('\\');
                if pn.len() > folder.len()
                    && pn.starts_with(folder)
                    && pn.as_bytes()[folder.len()] == b'\\'
                {
                    if best.map(|b| folder.len() > b.folder.len()).unwrap_or(true) {
                        best = Some(r);
                    }
                }
            }
            if let Some(r) = best {
                return Some(Ok(MatchInfo {
                    id: r
                        .refract_id
                        .clone()
                        .unwrap_or_else(|| format!("rule:{}", r.id)),
                    name: r.game_name.clone(),
                    steam_ids: Vec::new(),
                    refract_id: r.refract_id.clone(),
                    exe_path: Some(p.to_string()),
                    reason: format!("rule: {}", r.folder),
                }));
            }
        }
        match self.cache.lookup_process(name, path) {
            ProcessMatch::Found {
                game,
                ambiguous,
                via,
            } => Some(Ok(MatchInfo {
                id: game.id.clone(),
                name: game.name.clone(),
                steam_ids: game.steam_ids.clone(),
                refract_id: None,
                exe_path: path.map(|s| s.to_string()),
                reason: format!(
                    "discord {}{}",
                    match via {
                        MatchVia::DiscordPath => "path",
                        MatchVia::DiscordName => "name",
                        MatchVia::DiscordFolder => "folder+name",
                    },
                    if ambiguous { " (ambiguous)" } else { "" }
                ),
            })),
            ProcessMatch::SkippedNoPath => {
                Some(Err(format!("{} -> skipped (path unavailable)", name)))
            }
            ProcessMatch::None => None,
        }
    }

    fn finalize_active(&mut self, sync: bool) {
        if let Some(mut act) = self.active.take() {
            if !act.paused {
                act.accumulated_secs += act.last_tick.elapsed().as_secs();
            }
            let now_str = chrono::Utc::now().to_rfc3339();
            let _ =
                self.storage
                    .close_session(act.session_id, act.accumulated_secs as i64, &now_str);
            if sync && act.accumulated_secs >= 60 && self.has_auth {
                let _ = self.sync_tx.send(SyncRequest {
                    session_id: act.session_id,
                    game_key: act.game_key.clone(),
                    game_name: act.name.clone(),
                    minutes: (act.accumulated_secs / 60) as u32,
                    refract_id: act.refract_id.clone(),
                    steam_ids: act.steam_ids.clone(),
                });
            }
            self.reload_summaries();
        }
    }

    fn stop_active_and_suppress(&mut self) {
        if let Some(act) = self.active.as_ref() {
            let key = act.game_key.clone();
            let name = act.name.clone();
            self.finalize_active(true);
            self.suppressed_game_key = Some(key);
            self.suppressed_game_name = Some(name.clone());
            self.set_notice(format!("Stopped tracking {} and saved session", name), false);
        }
    }

    fn resume_suppressed(&mut self) {
        if let Some(info) = self.last_matched.clone() {
            self.suppressed_game_key = None;
            self.suppressed_game_name = None;
            let name = info.name.clone();
            self.start_active(info);
            self.set_notice(format!("Tracking {}", name), false);
        }
    }

    fn start_active(&mut self, info: MatchInfo) {
        let now_str = chrono::Utc::now().to_rfc3339();
        if let Ok(session_id) = self.storage.insert_open_session(
            &info.id,
            &info.name,
            &now_str,
            info.exe_path.as_deref(),
            info.refract_id.as_deref(),
        ) {
            self.active = Some(ActiveGame {
                session_id,
                game_key: info.id,
                name: info.name,
                steam_ids: info.steam_ids,
                refract_id: info.refract_id,
                exe_path: info.exe_path,
                accumulated_secs: 0,
                last_tick: Instant::now(),
                paused: false,
            });
            self.reload_summaries();
        }
    }

    fn toggle_pause(&mut self) {
        if let Some(ref mut act) = self.active {
            if act.paused {
                act.paused = false;
                act.last_tick = Instant::now();
                let _ = self.storage.set_session_paused(act.session_id, false);
                let name = act.name.clone();
                self.set_notice(format!("Resumed tracking {}", name), false);
            } else {
                act.accumulated_secs += act.last_tick.elapsed().as_secs();
                act.paused = true;
                let now_str = chrono::Utc::now().to_rfc3339();
                let _ = self.storage.checkpoint_session(
                    act.session_id,
                    act.accumulated_secs as i64,
                    &now_str,
                );
                let _ = self.storage.set_session_paused(act.session_id, true);
                let name = act.name.clone();
                // Do not sync mid-session on pause; Refract adds `req.minutes` onto total playtime,
                // so partial syncs would double-count when the session later resumes and closes.
                self.set_notice(format!("Paused tracking {}", name), false);
            }
            self.reload_summaries();
        }
    }

    fn tick_active(&mut self) {
        if let Some(ref mut act) = self.active {
            if !act.paused {
                let elapsed = act.last_tick.elapsed().as_secs();
                if elapsed > 0 {
                    act.accumulated_secs += elapsed;
                    act.last_tick = Instant::now();
                    if act.accumulated_secs % 60 < elapsed {
                        let now_str = chrono::Utc::now().to_rfc3339();
                        let _ = self.storage.checkpoint_session(
                            act.session_id,
                            act.accumulated_secs as i64,
                            &now_str,
                        );
                        self.reload_summaries();
                    }
                }
            }
        }
    }

    fn set_auth(&mut self, personal_key: Option<String>, oauth: Option<OAuthTokens>) {
        let rt = Self::rt();
        let has = personal_key.as_ref().is_some_and(|k| !k.is_empty()) || oauth.is_some();
        rt.block_on(async {
            let mut guard = self.auth.store.lock().await;
            guard.personal_key = personal_key;
            guard.oauth = oauth;
            guard.username = None;
            guard.save().ok();
            drop(guard);
            if has {
                if let Ok(u) = self.auth.whoami().await {
                    let mut guard = self.auth.store.lock().await;
                    guard.username = Some(u);
                    guard.save().ok();
                }
            }
        });
        let snapshot = rt.block_on(self.auth.snapshot());
        self.has_auth = snapshot.has_credentials();
        self.signed_in = snapshot.signed_in_summary();
        if self.has_auth {
            self.queue_pending_syncs();
        }
    }

    fn apply_tokens(&mut self, tokens: OAuthTokens) {
        self.set_auth(None, Some(tokens));
    }

    fn resolve_discord_game(&self, key: &str, name: &str) -> Option<&crate::discord_cache::DiscordGame> {
        self.cache.game_by_id(key).or_else(|| self.cache.game_by_title(name))
    }

    fn icon_for(
        &mut self,
        key: &str,
        name: &str,
        exe_path: Option<&str>,
        folder: Option<&str>,
    ) -> Option<PathBuf> {
        if let Some(cached) = self.icon_cache.get(key) {
            return cached.clone();
        }
        let dest = icons::icon_path_for_key(key);
        if dest.exists() {
            self.icon_cache.insert(key.to_string(), Some(dest.clone()));
            return Some(dest);
        }
        // 1. Discord CDN app icon
        let (dg_id, dg_icon_hash, dg_steam) = {
            let dg = self.resolve_discord_game(key, name);
            (
                dg.map(|g| g.id.clone()),
                dg.and_then(|g| g.icon_hash.clone()),
                dg.and_then(|g| g.steam_ids.first().cloned()),
            )
        };
        let meta = self.storage.get_game_meta(key);
        let icon_hash = dg_icon_hash.or_else(|| meta.as_ref().and_then(|m| m.discord_icon_hash.clone()));
        let discord_id = dg_id.clone().unwrap_or_else(|| key.to_string());
        if let Some(ref hash) = icon_hash {
            if !discord_id.starts_with("rule:")
                && icons::download_discord_icon(&discord_id, hash, &dest).is_ok()
                && dest.exists()
            {
                self.icon_cache.insert(key.to_string(), Some(dest.clone()));
                let _ = self.storage.upsert_game_meta(&GameMeta {
                    game_key: key.to_string(),
                    refract_id: meta.as_ref().and_then(|m| m.refract_id.clone()),
                    rmdb_id: meta.as_ref().and_then(|m| m.rmdb_id.clone()),
                    discord_icon_hash: Some(hash.clone()),
                    steam_id: dg_steam.clone(),
                });
                return Some(dest);
            }
        }
        // 2. Local exe icon
        let exe = exe_path
            .map(PathBuf::from)
            .or_else(|| folder.and_then(|f| icons::find_primary_exe(&PathBuf::from(f))));
        if let Some(ref exe) = exe {
            if icons::extract_exe_icon(exe, &dest).is_ok() && dest.exists() {
                self.icon_cache.insert(key.to_string(), Some(dest.clone()));
                return Some(dest);
            }
        }
        self.icon_cache.insert(key.to_string(), None);
        None
    }

    fn cover_for(&mut self, key: &str, name: &str) -> Option<PathBuf> {
        if let Some(cached) = self.cover_cache.get(key) {
            return cached.clone();
        }
        let dest = icons::cover_path_for_key(key);
        if dest.exists() {
            self.cover_cache.insert(key.to_string(), Some(dest.clone()));
            return Some(dest);
        }
        let dg = self.resolve_discord_game(key, name);
        let meta = self.storage.get_game_meta(key);
        let steam_id = dg
            .and_then(|g| g.steam_ids.first().cloned())
            .or_else(|| meta.as_ref().and_then(|m| m.steam_id.clone()));
        if let Some(ref sid) = steam_id {
            if icons::download_steam_cover(sid, &dest).is_ok() && dest.exists() {
                self.cover_cache.insert(key.to_string(), Some(dest.clone()));
                return Some(dest);
            }
        }
        self.cover_cache.insert(key.to_string(), None);
        None
    }

    fn refract_url_for(&self, key: &str, name: &str, rmdb_id: Option<&str>) -> Option<String> {
        if let Some(r) = rmdb_id {
            if !r.is_empty() {
                return Some(format!("https://getrefract.app/game/{}", r));
            }
        }
        if let Some(m) = self.storage.get_game_meta(key) {
            if let Some(r) = m.rmdb_id {
                if !r.is_empty() {
                    return Some(format!("https://getrefract.app/game/{}", r));
                }
            }
        }
        // If we have a refract id but no rmdb yet, still link to catalogue search by title
        // as a graceful fallback (user can find the game there).
        let _ = name;
        None
    }
}

struct GintokiView {
    model: Entity<AppModel>,
    menu_installed: bool,
    key_input: Entity<TextInput>,
    client_input: Entity<TextInput>,
    port_input: Entity<TextInput>,
    add_search_input: Entity<TextInput>,
}

impl GintokiView {
    fn new(model: Entity<AppModel>, cx: &mut Context<Self>) -> Self {
        let (client_id, port) = {
            let m = model.read(cx);
            (m.client_id.clone(), m.loopback_port)
        };
        let key_input = cx.new(|cx| TextInput::new("rfk_... personal API key", true, cx));
        let client_input = cx
            .new(|cx| TextInput::new_with_value("OAuth client ID", false, &client_id, cx));
        let port_input =
            cx.new(|cx| TextInput::new_with_value("49180", false, &port.to_string(), cx));
        let add_search_input = cx.new(|cx| TextInput::new("Search your Refract library…", false, cx));
        cx.observe(&key_input, |_, _, cx| cx.notify()).detach();
        cx.observe(&client_input, |_, _, cx| cx.notify()).detach();
        cx.observe(&port_input, |_, _, cx| cx.notify()).detach();
        cx.observe(&add_search_input, |_, _, cx| cx.notify()).detach();
        Self {
            model,
            menu_installed: false,
            key_input,
            client_input,
            port_input,
            add_search_input,
        }
    }
}

fn format_duration(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{}h {:02}m {:02}s", h, m, s)
    } else if m > 0 {
        format!("{}m {:02}s", m, s)
    } else {
        format!("{}s", s)
    }
}

fn format_minutes(mins: i64) -> String {
    if mins <= 0 {
        "0m".to_string()
    } else if mins >= 60 {
        let h = mins / 60;
        let m = mins % 60;
        if m > 0 {
            format!("{}h {}m", h, m)
        } else {
            format!("{}h", h)
        }
    } else {
        format!("{}m", mins)
    }
}

fn format_datetime(iso: &str) -> String {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(iso) {
        dt.with_timezone(&chrono::Local)
            .format("%b %d, %Y  ·  %H:%M")
            .to_string()
    } else {
        iso.to_string()
    }
}

fn format_time_range(started_at: &str, ended_at: &str, is_open: bool) -> String {
    let start = chrono::DateTime::parse_from_rfc3339(started_at)
        .ok()
        .map(|dt| dt.with_timezone(&chrono::Local).format("%H:%M").to_string());
    let end = chrono::DateTime::parse_from_rfc3339(ended_at)
        .ok()
        .map(|dt| dt.with_timezone(&chrono::Local).format("%H:%M").to_string());
    match (start, end, is_open) {
        (Some(s), _, true) => format!("Started {} · ongoing", s),
        (Some(s), Some(e), false) if s != e => format!("{} – {}", s, e),
        (Some(s), _, false) => s,
        _ => String::new(),
    }
}

fn format_relative_date(iso: &str) -> String {
    let Ok(dt) = chrono::DateTime::parse_from_rfc3339(iso) else {
        return iso.to_string();
    };
    let local = dt.with_timezone(&chrono::Local);
    let today = chrono::Local::now().date_naive();
    let date = local.date_naive();
    let diff = (today - date).num_days();
    if diff == 0 {
        format!("Today, {}", local.format("%H:%M"))
    } else if diff == 1 {
        format!("Yesterday, {}", local.format("%H:%M"))
    } else if diff < 7 {
        local.format("%a, %H:%M").to_string()
    } else {
        local.format("%b %d, %Y").to_string()
    }
}

fn svg_icon(data: &'static [u8], size_px: f32, color: u32) -> impl IntoElement {
    svg()
        .data(data)
        .size(px(size_px))
        .flex_shrink_0()
        .text_color(rgb(color))
}

impl Render for GintokiView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.menu_installed {
            #[cfg(windows)]
            winmenu::install_from_window(window);
            self.menu_installed = true;
        }

        let view = self.model.read(cx).view;
        let narrow = window.viewport_size().width < px(680.0);

        let top_bar = self.render_top_bar(view, cx);
        let content = match view {
            ViewMode::Settings => self.render_settings(cx),
            ViewMode::AddGame => self.render_add_game(cx),
            ViewMode::Home => self.render_home(narrow, cx),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme::BG_BASE))
            .text_color(rgb(theme::TEXT_PRIMARY))
            .child(top_bar)
            .child(content)
            .into_any_element()
    }
}

impl GintokiView {
    fn render_top_bar(&mut self, view: ViewMode, cx: &mut Context<Self>) -> AnyElement {
        let left = if view == ViewMode::Home {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .size(px(30.))
                        .rounded(px(8.))
                        .bg(rgb(theme::BG_RAISED))
                        .border_1()
                        .border_color(rgb(theme::BORDER_SUBTLE))
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            img(crate::config::data_dir().join("gintoki_logo.png"))
                                .size(px(28.))
                                .with_fallback(|| {
                                    div()
                                        .size(px(28.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(rgb(theme::ACCENT))
                                        .font_weight(FontWeight::BOLD)
                                        .text_sm()
                                        .child("G")
                                        .into_any_element()
                                }),
                        ),
                )
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT_PRIMARY))
                        .child("gintoki"),
                )
        } else {
            let title = if view == ViewMode::Settings {
                "Settings"
            } else {
                "Add game"
            };
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .id("top-back")
                        .size(px(30.))
                        .rounded(px(8.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(theme::BG_HOVER)))
                        .child(svg_icon(ui_icons::BACK, 16.0, theme::TEXT_SECONDARY))
                        .tooltip(tooltip_view("Back"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |m, cx| {
                                m.view = ViewMode::Home;
                                cx.notify();
                            });
                        })),
                )
                .child(
                    div()
                        .text_size(px(15.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT_PRIMARY))
                        .child(title),
                )
        };

        let right = if view == ViewMode::Settings {
            div().into_any_element()
        } else {
            div()
                .id("open-settings")
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(8.))
                .bg(rgb(theme::BG_SURFACE))
                .border_1()
                .border_color(rgb(theme::BORDER_SUBTLE))
                .cursor_pointer()
                .hover(|s| {
                    s.bg(rgb(theme::BG_HOVER))
                        .border_color(rgb(theme::BORDER_STRONG))
                })
                .child(svg_icon(ui_icons::SETTINGS, 14.5, theme::TEXT_SECONDARY))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(theme::TEXT_SECONDARY))
                        .child("Settings"),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.model.update(cx, |m, cx| {
                        m.view = ViewMode::Settings;
                        cx.notify();
                    });
                }))
                .into_any_element()
        };

        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(52.))
            .flex_shrink_0()
            .px(px(18.))
            .bg(rgb(theme::BG_SURFACE))
            .border_b_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .child(left)
            .child(right)
            .into_any_element()
    }

    fn render_home(&mut self, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let (
            summaries,
            active_info,
            selected_game,
            selected_logs,
            notice,
            notice_open_settings,
            suppressed_name,
        ) = {
            let m = self.model.read(cx);
            let act = m.active.as_ref().map(|a| {
                (
                    a.session_id,
                    a.name.clone(),
                    a.live_secs(),
                    a.paused,
                    a.game_key.clone(),
                    a.exe_path.clone(),
                )
            });
            let suppressed_running = m
                .suppressed_game_key
                .as_ref()
                .zip(m.last_matched.as_ref())
                .is_some_and(|(sk, lm)| sk == &lm.id);
            (
                m.summaries.clone(),
                act,
                m.selected_game.clone(),
                m.selected_logs.clone(),
                m.notice.clone(),
                m.notice_open_settings,
                if suppressed_running {
                    m.suppressed_game_name.clone()
                } else {
                    None
                },
            )
        };

        let has_selected = selected_game.is_some();
        let has_active = active_info.is_some();

        // Build game rows list
        let list_panel = self.render_game_list(
            &summaries,
            active_info.as_ref(),
            selected_game.as_ref(),
            has_active,
            has_selected,
            cx,
        );

        // Main pane: full-width list when nothing selected, or inline master-detail split when a game is clicked
        let main_area: AnyElement = if let Some(sel) = selected_game {
            let detail_panel = self.render_logs_panel(
                &sel,
                &selected_logs,
                active_info.as_ref(),
                narrow,
                cx,
            );
            if narrow {
                div()
                    .flex()
                    .flex_1()
                    .overflow_hidden()
                    .child(detail_panel)
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w(px(330.))
                            .flex_shrink_0()
                            .h_full()
                            .overflow_hidden()
                            .border_r_1()
                            .border_color(rgb(theme::BORDER_SUBTLE))
                            .child(list_panel),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .h_full()
                            .overflow_hidden()
                            .child(detail_panel),
                    )
                    .into_any_element()
            }
        } else {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .overflow_hidden()
                .child(list_panel)
                .into_any_element()
        };

        // Optional subtle inline notice strip (sync result / pause / error)
        let notice_bar = notice.map(|(msg, is_err)| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .px(px(18.))
                .py(px(7.))
                .flex_shrink_0()
                .bg(if is_err {
                    rgb(theme::DANGER_BG)
                } else {
                    rgb(theme::BG_RAISED)
                })
                .border_t_1()
                .border_color(if is_err {
                    rgb(0x4c2329)
                } else {
                    rgb(theme::BORDER_SUBTLE)
                })
                .child(
                    div()
                        .text_xs()
                        .truncate()
                        .text_color(if is_err {
                            rgb(theme::DANGER)
                        } else {
                            rgb(theme::TEXT_SECONDARY)
                        })
                        .child(msg),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .children(notice_open_settings.then(|| {
                            div()
                                .id("notice-open-settings")
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(6.))
                                .bg(rgb(theme::BG_RAISED))
                                .border_1()
                                .border_color(rgb(theme::BORDER_STRONG))
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(theme::TEXT_PRIMARY))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(theme::BG_HOVER)))
                                .child("Open Settings")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.model.update(cx, |m, cx| {
                                        m.notice = None;
                                        m.notice_open_settings = false;
                                        m.view = ViewMode::Settings;
                                        cx.notify();
                                    });
                                }))
                        }))
                        .child(
                            div()
                                .id("dismiss-notice")
                                .p(px(2.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(theme::BG_HOVER)))
                                .child(svg_icon(ui_icons::CLOSE, 12.0, theme::TEXT_MUTED))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.model.update(cx, |m, cx| {
                                        m.notice = None;
                                        m.notice_open_settings = false;
                                        cx.notify();
                                    });
                                })),
                        ),
                )
        });

        let bottom_dock = self.render_bottom_dock(active_info, suppressed_name, cx);

        div()
            .flex()
            .flex_col()
            .flex_1()
            .overflow_hidden()
            .child(main_area)
            .children(notice_bar)
            .child(bottom_dock)
            .into_any_element()
    }

    fn render_game_list(
        &mut self,
        summaries: &[GameSummary],
        active_info: Option<&(i64, String, u64, bool, String, Option<String>)>,
        selected_game: Option<&GameSummary>,
        has_active: bool,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        for game in summaries {
            let icon_path = self.model.update(cx, |m, _| {
                m.icon_for(
                    &game.key,
                    &game.name,
                    game.exe_path.as_deref(),
                    game.folder.as_deref(),
                )
            });
            let cover_path = self.model.update(cx, |m, _| m.cover_for(&game.key, &game.name));
            let refract_url = self.model.read(cx).refract_url_for(
                &game.key,
                &game.name,
                game.rmdb_id.as_deref(),
            );
            let active_match = active_info.filter(|a| a.4 == game.key);
            let is_active = active_match.is_some();
            let is_paused = active_match.is_some_and(|a| a.3);
            let is_selected = selected_game.is_some_and(|s| s.key == game.key);

            let total_label = if game.session_count == 0 {
                "—".to_string()
            } else {
                format_minutes(game.total_minutes)
            };
            let meta_label = if let Some(a) = active_match {
                if a.3 {
                    format!("Paused · {}", format_duration(a.2))
                } else {
                    format!("Playing · {}", format_duration(a.2))
                }
            } else if game.last_played_at.is_empty() {
                "Added manually".to_string()
            } else {
                format!(
                    "{} · {} {}",
                    format_relative_date(&game.last_played_at),
                    game.session_count,
                    if game.session_count == 1 {
                        "session"
                    } else {
                        "sessions"
                    }
                )
            };
            let g_key = game.key.clone();
            let g_name_for_link = game.name.clone();
            let cover_w = if compact { 30.0 } else { 34.0 };
            let cover_h = cover_w * 1.4;

            let art = if let Some(ref cp) = cover_path {
                game_cover_element(cp.clone(), &game.name, cover_w, cover_h)
            } else {
                game_icon_element(icon_path.clone(), &game.name, if compact { 38.0 } else { 42.0 })
            };

            let icon_with_dot = div()
                .relative()
                .flex_shrink_0()
                .child(art)
                .children(is_active.then(|| {
                    div()
                        .absolute()
                        .bottom(px(-2.))
                        .right(px(-2.))
                        .size(px(11.))
                        .rounded(px(6.))
                        .bg(rgb(if is_selected {
                            theme::BG_SELECTED
                        } else {
                            theme::BG_RAISED
                        }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .size(px(7.))
                                .rounded(px(4.))
                                .bg(rgb(if is_paused {
                                    theme::PAUSED
                                } else {
                                    theme::LIVE
                                })),
                        )
                }));

            let name_el: AnyElement = if let Some(url) = refract_url.clone() {
                game_title_link(
                    cx,
                    format!("row-link-{}", game.key),
                    game.name.clone(),
                    url,
                    13.5,
                    FontWeight::SEMIBOLD,
                )
            } else {
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .truncate()
                    .child(g_name_for_link)
                    .into_any_element()
            };

            rows.push(
                div()
                    .id(SharedString::from(format!("game-row-{}", game.key)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(10.))
                    .bg(rgb(if is_selected {
                        theme::BG_SELECTED
                    } else {
                        theme::BG_SURFACE
                    }))
                    .border_1()
                    .border_color(rgb(if is_selected {
                        theme::ACCENT
                    } else if is_active {
                        if is_paused {
                            0x4a3b1f
                        } else {
                            0x1e4a34
                        }
                    } else {
                        theme::BORDER_SUBTLE
                    }))
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(rgb(if is_selected {
                            theme::BG_SELECTED
                        } else {
                            theme::BG_HOVER
                        }))
                        .border_color(rgb(if is_selected {
                            theme::ACCENT
                        } else {
                            theme::BORDER_STRONG
                        }))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.model.update(cx, |m, cx| {
                            m.select_game_by_key(&g_key, true);
                            cx.notify();
                        });
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .flex_1()
                            .overflow_hidden()
                            .child(icon_with_dot)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .flex_1()
                                    .overflow_hidden()
                                    .child(name_el)
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(rgb(if is_active {
                                                if is_paused {
                                                    theme::PAUSED
                                                } else {
                                                    theme::LIVE
                                                }
                                            } else {
                                                theme::TEXT_MUTED
                                            }))
                                            .truncate()
                                            .child(meta_label),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .flex_shrink_0()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(if is_selected {
                                        theme::ACCENT
                                    } else if game.session_count == 0 {
                                        theme::TEXT_MUTED
                                    } else {
                                        theme::TEXT_PRIMARY
                                    }))
                                    .child(total_label),
                            )
                            .child(svg_icon(
                                ui_icons::CHEVRON_RIGHT,
                                14.0,
                                if is_selected {
                                    theme::ACCENT
                                } else {
                                    theme::TEXT_MUTED
                                },
                            )),
                    )
                    .into_any_element(),
            );
        }

        if rows.is_empty() {
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .py(px(64.))
                    .px(px(24.))
                    .gap(px(12.))
                    .child(
                        div()
                            .size(px(48.))
                            .rounded(px(12.))
                            .bg(rgb(theme::BG_RAISED))
                            .border_1()
                            .border_color(rgb(theme::BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(svg_icon(ui_icons::GAMEPAD, 22.0, theme::TEXT_MUTED)),
                    )
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child("No games tracked yet"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child("Launch a game to start logging automatically, or add one manually below."),
                    )
                    .into_any_element(),
            );
        }

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(18.))
            .pt(px(14.))
            .pb(px(8.))
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_SECONDARY))
                            .child("Games"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .px(px(7.))
                            .py(px(1.))
                            .rounded(px(10.))
                            .bg(rgb(theme::BG_RAISED))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(format!("{}", summaries.len())),
                    ),
            )
            // Keep "+ Add game" reachable even when a game is actively playing
            .children(has_active.then(|| {
                div()
                    .id("header-add-game")
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(theme::BG_HOVER)))
                    .child(svg_icon(ui_icons::PLUS, 13.0, theme::ACCENT))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::ACCENT))
                            .child("Add game"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.update(cx, |m, cx| {
                            start_add_game_flow(m);
                            cx.notify();
                        });
                    }))
            }));

        div()
            .flex()
            .flex_col()
            .flex_1()
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .id("home-list")
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .px(px(16.))
                    .pb(px(16.))
                    .overflow_y_scroll()
                    .flex_1()
                    .children(rows),
            )
            .into_any_element()
    }

    fn render_logs_panel(
        &mut self,
        game: &GameSummary,
        logs: &[SessionLog],
        active_info: Option<&(i64, String, u64, bool, String, Option<String>)>,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let icon_path = self.model.update(cx, |m, _| {
            m.icon_for(
                &game.key,
                &game.name,
                game.exe_path.as_deref(),
                game.folder.as_deref(),
            )
        });
        let cover_path = self.model.update(cx, |m, _| m.cover_for(&game.key, &game.name));
        let refract_url = self.model.read(cx).refract_url_for(
            &game.key,
            &game.name,
            game.rmdb_id.as_deref(),
        );
        let session_word = if logs.len() == 1 {
            "session"
        } else {
            "sessions"
        };

        let mut log_rows: Vec<AnyElement> = Vec::new();
        for log in logs {
            let live_match = active_info.filter(|a| a.0 == log.id);
            let duration_secs = if let Some(a) = live_match {
                a.2
            } else if log.seconds > 0 {
                log.seconds as u64
            } else {
                (log.minutes.max(0) * 60) as u64
            };
            let duration_str = format_duration(duration_secs);
            let range_str = format_time_range(&log.started_at, &log.ended_at, log.is_open);

            let (badge_label, badge_bg, badge_fg) = if let Some(a) = live_match {
                if a.3 {
                    ("Paused", theme::PAUSED_BG, theme::PAUSED)
                } else {
                    ("Live", theme::LIVE_BG, theme::LIVE)
                }
            } else if log.is_open {
                ("Open", theme::PAUSED_BG, theme::PAUSED)
            } else if log.synced_targets.split(',').any(|t| t == "refract") {
                ("Synced", theme::ACCENT_TINT, theme::ACCENT)
            } else if duration_secs >= 60 {
                ("Local", theme::BG_RAISED, theme::TEXT_SECONDARY)
            } else {
                ("< 1m", theme::BG_RAISED, theme::TEXT_MUTED)
            };

            log_rows.push(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .px(px(14.))
                    .py(px(11.))
                    .rounded(px(9.))
                    .bg(rgb(theme::BG_RAISED))
                    .border_1()
                    .border_color(rgb(theme::BORDER_SUBTLE))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .flex_1()
                            .overflow_hidden()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(theme::TEXT_PRIMARY))
                                    .truncate()
                                    .child(format_datetime(&log.started_at)),
                            )
                            .children((!range_str.is_empty()).then(|| {
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child(range_str)
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .flex_shrink_0()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::TEXT_PRIMARY))
                                    .child(duration_str),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .px(px(8.))
                                    .py(px(3.))
                                    .rounded(px(6.))
                                    .bg(rgb(badge_bg))
                                    .text_color(rgb(badge_fg))
                                    .child(badge_label),
                            ),
                    )
                    .into_any_element(),
            );
        }

        if log_rows.is_empty() {
            log_rows.push(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .py(px(48.))
                    .px(px(20.))
                    .gap(px(10.))
                    .child(svg_icon(ui_icons::CLOCK, 22.0, theme::TEXT_MUTED))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::TEXT_SECONDARY))
                            .child("No sessions recorded yet"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child("Launch the game and Gintoki will record sessions here."),
                    )
                    .into_any_element(),
            );
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .h_full()
            .bg(rgb(theme::BG_SURFACE))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .px(px(18.))
                    .py(px(16.))
                    .border_b_1()
                    .border_color(rgb(theme::BORDER_SUBTLE))
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .flex_1()
                            .overflow_hidden()
                            .children(narrow.then(|| {
                                div()
                                    .id("logs-back-narrow")
                                    .size(px(28.))
                                    .rounded(px(7.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(theme::BG_HOVER)))
                                    .child(svg_icon(ui_icons::BACK, 15.0, theme::TEXT_SECONDARY))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.model.update(cx, |m, cx| {
                                            m.selected_game = None;
                                            m.selected_logs.clear();
                                            cx.notify();
                                        });
                                    }))
                            }))
                            .child(if let Some(ref cp) = cover_path {
                                game_cover_element(cp.clone(), &game.name, 36.0, 50.0)
                            } else {
                                game_icon_element(icon_path, &game.name, 44.0)
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .flex_1()
                                    .overflow_hidden()
                                    .child(if let Some(url) = refract_url.clone() {
                                        game_title_link(
                                            cx,
                                            "logs-title-link",
                                            game.name.clone(),
                                            url,
                                            16.0,
                                            FontWeight::SEMIBOLD,
                                        )
                                    } else {
                                        div()
                                            .text_size(px(16.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(theme::TEXT_PRIMARY))
                                            .truncate()
                                            .child(game.name.clone())
                                            .into_any_element()
                                    })
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(rgb(theme::TEXT_SECONDARY))
                                            .truncate()
                                            .child(format!(
                                                "{} total · {} {}",
                                                format_minutes(game.total_minutes),
                                                logs.len(),
                                                session_word
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("close-logs")
                            .size(px(28.))
                            .rounded(px(7.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(theme::BG_HOVER)))
                            .tooltip(tooltip_view("Close logs"))
                            .child(svg_icon(ui_icons::CLOSE, 15.0, theme::TEXT_SECONDARY))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.model.update(cx, |m, cx| {
                                    m.selected_game = None;
                                    m.selected_logs.clear();
                                    cx.notify();
                                });
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(18.))
                    .pt(px(12.))
                    .pb(px(6.))
                    .flex_shrink_0()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child("Sessions · Latest first"),
                    ),
            )
            .child(
                div()
                    .id("logs-scroll")
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .px(px(18.))
                    .pb(px(18.))
                    .overflow_y_scroll()
                    .flex_1()
                    .children(log_rows),
            )
            .into_any_element()
    }

    fn render_bottom_dock(
        &mut self,
        active_info: Option<(i64, String, u64, bool, String, Option<String>)>,
        suppressed_name: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Centered rounded pill containing game info + controls.
        let dock_shell = |inner: AnyElement| {
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(78.))
                .flex_shrink_0()
                .px(px(18.))
                .bg(rgb(theme::BG_SURFACE))
                .border_t_1()
                .border_color(rgb(theme::BORDER_SUBTLE))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .max_w(px(640.))
                        .w_full()
                        .justify_center()
                        .px(px(16.))
                        .py(px(10.))
                        .rounded(px(16.))
                        .bg(rgb(theme::BG_RAISED))
                        .border_1()
                        .border_color(rgb(theme::BORDER_STRONG))
                        .child(inner),
                )
                .into_any_element()
        };
        // Idle dock: just the add-game button centered, no pill outline.
        let idle_dock = |inner: AnyElement| {
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(78.))
                .flex_shrink_0()
                .px(px(18.))
                .bg(rgb(theme::BG_SURFACE))
                .border_t_1()
                .border_color(rgb(theme::BORDER_SUBTLE))
                .child(inner)
                .into_any_element()
        };

        if let Some((_sid, name, secs, paused, key, exe_path)) = active_info {
            let icon_path = self.model.update(cx, |m, _| {
                m.icon_for(&key, &name, exe_path.as_deref(), None)
            });
            let cover_path = self.model.update(cx, |m, _| m.cover_for(&key, &name));
            let refract_url = self.model.read(cx).refract_url_for(&key, &name, None);
            let key_for_info = key.clone();
            let key_for_logs = key.clone();

            let title_el: AnyElement = if let Some(url) = refract_url.clone() {
                game_title_link(
                    cx,
                    "dock-title-link",
                    name.clone(),
                    url,
                    14.0,
                    FontWeight::SEMIBOLD,
                )
            } else {
                div()
                    .id("dock-active-info")
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .truncate()
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(theme::ACCENT)))
                    .child(name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.model.update(cx, |m, cx| {
                            m.select_game_by_key(&key_for_info, false);
                            cx.notify();
                        });
                    }))
                    .into_any_element()
            };

            let info = div()
                .flex()
                .items_center()
                .gap(px(12.))
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(if let Some(ref cp) = cover_path {
                    game_cover_element(cp.clone(), &name, 30.0, 42.0)
                } else {
                    game_icon_element(icon_path, &name, 40.0)
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(title_el)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .size(px(7.))
                                        .rounded(px(4.))
                                        .flex_shrink_0()
                                        .bg(rgb(if paused {
                                            theme::PAUSED
                                        } else {
                                            theme::LIVE
                                        })),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(if paused {
                                            theme::PAUSED
                                        } else {
                                            theme::LIVE
                                        }))
                                        .child(if paused { "Paused" } else { "Tracking" }),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::TEXT_MUTED))
                                        .child("·"),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(theme::TEXT_SECONDARY))
                                        .child(format_duration(secs)),
                                ),
                        ),
                );

            let divider = div()
                .w(px(1.))
                .h(px(32.))
                .flex_shrink_0()
                .bg(rgb(theme::BORDER_STRONG));

            let controls = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .flex_shrink_0()
                .child(
                    div()
                        .id("pause-btn")
                        .size(px(36.))
                        .rounded(px(18.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgb(if paused {
                            theme::ACCENT
                        } else {
                            theme::BG_SURFACE
                        }))
                        .border_1()
                        .border_color(rgb(if paused {
                            theme::ACCENT
                        } else {
                            theme::BORDER_STRONG
                        }))
                        .cursor_pointer()
                        .hover(|s| {
                            s.bg(rgb(if paused {
                                theme::ACCENT_HOVER
                            } else {
                                theme::BG_HOVER
                            }))
                        })
                        .tooltip(tooltip_view(if paused {
                            "Resume tracking"
                        } else {
                            "Pause tracking"
                        }))
                        .child(svg_icon(
                            if paused {
                                ui_icons::PLAY
                            } else {
                                ui_icons::PAUSE
                            },
                            14.0,
                            if paused {
                                theme::ACCENT_INK
                            } else {
                                theme::TEXT_PRIMARY
                            },
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |m, cx| {
                                m.toggle_pause();
                                cx.notify();
                            });
                        })),
                )
                .child(
                    div()
                        .id("stop-btn")
                        .size(px(36.))
                        .rounded(px(18.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgb(theme::BG_SURFACE))
                        .border_1()
                        .border_color(rgb(theme::BORDER_STRONG))
                        .cursor_pointer()
                        .hover(|s| {
                            s.bg(rgb(theme::DANGER_BG))
                                .border_color(rgb(theme::DANGER))
                        })
                        .tooltip(tooltip_view("Stop & save session"))
                        .child(svg_icon(ui_icons::STOP, 13.0, theme::TEXT_SECONDARY))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |m, cx| {
                                m.stop_active_and_suppress();
                                cx.notify();
                            });
                        })),
                )
                .child(
                    div()
                        .id("dock-logs-btn")
                        .size(px(36.))
                        .rounded(px(18.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgb(theme::BG_SURFACE))
                        .border_1()
                        .border_color(rgb(theme::BORDER_STRONG))
                        .cursor_pointer()
                        .hover(|s| {
                            s.bg(rgb(theme::BG_HOVER))
                                .border_color(rgb(theme::ACCENT))
                        })
                        .tooltip(tooltip_view("Show session logs"))
                        .child(svg_icon(ui_icons::LIST, 15.0, theme::TEXT_SECONDARY))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.model.update(cx, |m, cx| {
                                m.select_game_by_key(&key_for_logs, true);
                                cx.notify();
                            });
                        })),
                );

            let inner = div()
                .flex()
                .items_center()
                .gap(px(14.))
                .w_full()
                .child(info)
                .child(divider)
                .child(controls)
                .into_any_element();
            dock_shell(inner)
        } else if let Some(sname) = suppressed_name {
            let inner = div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .w_full()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .flex_1()
                        .overflow_hidden()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(rgb(theme::TEXT_MUTED))
                                .truncate()
                                .child(format!("Stopped tracking {}", sname)),
                        )
                        .child(
                            div()
                                .id("resume-suppressed-btn")
                                .px(px(10.))
                                .py(px(5.))
                                .rounded(px(7.))
                                .bg(rgb(theme::BG_SURFACE))
                                .border_1()
                                .border_color(rgb(theme::BORDER_STRONG))
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(theme::TEXT_PRIMARY))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(theme::BG_HOVER)))
                                .child("Track again")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.model.update(cx, |m, cx| {
                                        m.resume_suppressed();
                                        cx.notify();
                                    });
                                })),
                        ),
                )
                .child(self.add_game_primary_button(cx))
                .into_any_element();
            dock_shell(inner)
        } else {
            idle_dock(self.add_game_primary_button(cx))
        }
    }

    fn add_game_primary_button(&mut self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("add-game-btn")
            .flex()
            .items_center()
            .gap(px(7.))
            .px(px(18.))
            .py(px(9.))
            .rounded(px(9.))
            .bg(rgb(theme::ACCENT))
            .text_color(rgb(theme::ACCENT_INK))
            .text_size(px(13.5))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(|s| s.bg(rgb(theme::ACCENT_HOVER)))
            .child(svg_icon(ui_icons::PLUS, 15.0, theme::ACCENT_INK))
            .child("Add game")
            .on_click(cx.listener(|this, _, _, cx| {
                this.model.update(cx, |m, cx| {
                    start_add_game_flow(m);
                    cx.notify();
                });
            }))
            .into_any_element()
    }

    fn render_settings(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (
            has_auth,
            signed_in,
            login_status,
            loopback_port,
            device_info,
            days,
            poll_secs,
            cache_count,
            last_refresh,
            export_status,
            last_seen,
            rules,
        ) = {
            let m = self.model.read(cx);
            (
                m.has_auth,
                m.signed_in.clone(),
                m.login_status.clone(),
                m.loopback_port,
                m.device
                    .as_ref()
                    .map(|d| (d.user_code.clone(), d.verification_uri.clone())),
                m.config.discord_refresh_days,
                m.config.poll_interval_secs,
                m.cache.games.len(),
                m.config
                    .last_discord_refresh
                    .as_deref()
                    .map(format_relative_date)
                    .unwrap_or_else(|| "never".into()),
                m.export_status.clone(),
                m.last_seen.clone(),
                m.rules.clone(),
            )
        };
        let key_value = self.key_input.read(cx).value();
        let client_value = self.client_input.read(cx).value();
        let port_value = self.port_input.read(cx).value();
        let redirect = redirect_uri(loopback_port);

        div()
            .id("settings-root")
            .flex()
            .flex_col()
            .flex_1()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .w_full()
                    .p(px(22.))
                    // Refract Account section
                    .child(
                        section_card()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.))
                                    .child(section_title("Refract Account"))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .px(px(9.))
                                            .py(px(3.))
                                            .rounded(px(10.))
                                            .bg(rgb(if has_auth {
                                                theme::LIVE_BG
                                            } else {
                                                theme::BG_RAISED
                                            }))
                                            .text_color(rgb(if has_auth {
                                                theme::LIVE
                                            } else {
                                                theme::TEXT_MUTED
                                            }))
                                            .child(if has_auth { "Connected" } else { "Not signed in" }),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child(signed_in),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.))
                                    .pt(px(4.))
                                    .child(field_label("Personal API key"))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(div().flex_1().child(self.key_input.clone()))
                                            .child(action_button(
                                                cx,
                                                self.model.clone(),
                                                "save-key",
                                                "Save key",
                                                {
                                                    let key_value = key_value.clone();
                                                    move |m| {
                                                        let k = key_value.trim().to_string();
                                                        if k.is_empty() {
                                                            m.login_status =
                                                                "Enter a personal API key first."
                                                                    .into();
                                                        } else if !k.starts_with("rfk_") {
                                                            m.login_status =
                                                                "API key must start with rfk_."
                                                                    .into();
                                                        } else {
                                                            m.set_auth(Some(k), None);
                                                            m.login_status = format!(
                                                                "API key saved. {}",
                                                                m.signed_in
                                                            );
                                                        }
                                                    }
                                                },
                                            )),
                                    ),
                            )
                            .child(div().h(px(1.)).bg(rgb(theme::BORDER_SUBTLE)).my(px(4.)))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .child(field_label("OAuth sign-in"))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(rgb(theme::TEXT_MUTED))
                                            .child(format!("Redirect URI: {}", redirect)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(div().flex_1().child(self.client_input.clone()))
                                            .child(div().w(px(96.)).child(self.port_input.clone()))
                                            .child(action_button(
                                                cx,
                                                self.model.clone(),
                                                "save-oauth",
                                                "Save",
                                                {
                                                    let client_value = client_value.clone();
                                                    let port_value = port_value.clone();
                                                    move |m| {
                                                        let cid = client_value.trim().to_string();
                                                        let port = port_value
                                                            .trim()
                                                            .parse::<u16>()
                                                            .ok()
                                                            .filter(|p| *p >= 1024);
                                                        let Some(port) = port else {
                                                            m.login_status =
                                                                "Loopback port must be >= 1024."
                                                                    .into();
                                                            return;
                                                        };
                                                        let rt = AppModel::rt();
                                                        rt.block_on(async {
                                                            let mut g = m.auth.store.lock().await;
                                                            g.client_id = if cid.is_empty() {
                                                                None
                                                            } else {
                                                                Some(cid.clone())
                                                            };
                                                            g.loopback_port = port;
                                                            g.save().ok();
                                                        });
                                                        m.client_id = cid;
                                                        m.loopback_port = port;
                                                        m.login_status = format!(
                                                            "OAuth settings saved. URI: {}",
                                                            redirect_uri(port)
                                                        );
                                                    }
                                                },
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap(px(8.))
                                            .child(action_button(
                                                cx,
                                                self.model.clone(),
                                                "sign-in-pkce",
                                                "Sign in with browser",
                                                {
                                                    let client_value = client_value.clone();
                                                    let port_value = port_value.clone();
                                                    move |m| {
                                                        let cid = client_value.trim().to_string();
                                                        let port = port_value
                                                            .trim()
                                                            .parse::<u16>()
                                                            .ok()
                                                            .filter(|p| *p >= 1024);
                                                        let Some(port) = port else {
                                                            m.login_status =
                                                                "Set a valid loopback port and client ID first."
                                                                    .into();
                                                            return;
                                                        };
                                                        if cid.is_empty() {
                                                            m.login_status =
                                                                "Set your Refract OAuth client ID first."
                                                                    .into();
                                                            return;
                                                        }
                                                        let rt = AppModel::rt();
                                                        rt.block_on(async {
                                                            let mut g = m.auth.store.lock().await;
                                                            g.client_id = Some(cid.clone());
                                                            g.loopback_port = port;
                                                            g.save().ok();
                                                        });
                                                        m.client_id = cid.clone();
                                                        m.loopback_port = port;
                                                        let (tx, rx) = std::sync::mpsc::channel();
                                                        m.pkce_rx = Some(rx);
                                                        m.login_status =
                                                            "Waiting for approval in browser…"
                                                                .into();
                                                        std::thread::spawn(move || {
                                                            let res = pkce_login_blocking(&cid, port);
                                                            let _ = tx.send(res);
                                                        });
                                                    }
                                                },
                                            ))
                                            .child(action_button(
                                                cx,
                                                self.model.clone(),
                                                "sign-in-device",
                                                "Device code",
                                                {
                                                    let client_value = client_value.clone();
                                                    move |m| {
                                                        let cid = client_value.trim().to_string();
                                                        if cid.is_empty() {
                                                            m.login_status =
                                                                "Set your Refract OAuth client ID first."
                                                                    .into();
                                                            return;
                                                        }
                                                        let rt = AppModel::rt();
                                                        rt.block_on(async {
                                                            let mut g = m.auth.store.lock().await;
                                                            g.client_id = Some(cid.clone());
                                                            g.loopback_port = m.loopback_port;
                                                            g.save().ok();
                                                        });
                                                        m.client_id = cid.clone();
                                                        if m.device_rx.is_some() {
                                                            m.login_status =
                                                                "Device sign-in already starting…"
                                                                    .into();
                                                            return;
                                                        }
                                                        let (tx, rx) = std::sync::mpsc::channel();
                                                        m.device_rx = Some(rx);
                                                        m.login_status =
                                                            "Requesting device code…".into();
                                                        std::thread::spawn(move || {
                                                            let rt = tokio::runtime::Runtime::new()
                                                                .unwrap();
                                                            let _ = tx.send(
                                                                rt.block_on(device_start(&cid)),
                                                            );
                                                        });
                                                    }
                                                },
                                            ))
                                            .children(has_auth.then(|| {
                                                action_button(
                                                    cx,
                                                    self.model.clone(),
                                                    "sign-out",
                                                    "Sign out",
                                                    |m| {
                                                        m.set_auth(None, None);
                                                        m.device = None;
                                                        m.pkce_rx = None;
                                                        m.login_status = "Signed out.".into();
                                                    },
                                                )
                                            })),
                                    ),
                            )
                            .children((!login_status.is_empty()).then(|| {
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child(login_status)
                            }))
                            .children(device_info.map(|(code, uri)| {
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.))
                                    .p(px(10.))
                                    .rounded(px(8.))
                                    .bg(rgb(theme::ACCENT_TINT))
                                    .border_1()
                                    .border_color(rgb(theme::ACCENT))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .child(
                                                div()
                                                    .text_size(px(13.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(theme::TEXT_PRIMARY))
                                                    .child(format!("Code: {}", code)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                                    .child(uri),
                                            ),
                                    )
                                    .child(action_button(
                                        cx,
                                        self.model.clone(),
                                        "cancel-device",
                                        "Cancel",
                                        |m| {
                                            m.device = None;
                                            m.login_status = "Device sign-in cancelled.".into();
                                        },
                                    ))
                            })),
                    )
                    // Tracking & Cache section
                    .child(
                        section_card()
                            .child(section_title("Tracking & Cache"))
                            .child(setting_row(
                                "Process poll interval",
                                "How often Gintoki checks running games.",
                                stepper_control(
                                    cx,
                                    self.model.clone(),
                                    "poll",
                                    format!("{}s", poll_secs),
                                    |m| {
                                        if m.config.poll_interval_secs > 1 {
                                            m.config.poll_interval_secs -= 1;
                                            m.config.save().ok();
                                        }
                                    },
                                    |m| {
                                        m.config.poll_interval_secs =
                                            m.config.poll_interval_secs.saturating_add(1);
                                        m.config.save().ok();
                                    },
                                ),
                            ))
                            .child(setting_row(
                                "Discord game list refresh",
                                "Refresh interval for auto-detection database.",
                                stepper_control(
                                    cx,
                                    self.model.clone(),
                                    "days",
                                    format!("{}d", days),
                                    |m| {
                                        if m.config.discord_refresh_days > 1 {
                                            m.config.discord_refresh_days -= 1;
                                            m.config.save().ok();
                                        }
                                    },
                                    |m| {
                                        m.config.discord_refresh_days =
                                            m.config.discord_refresh_days.saturating_add(1);
                                        m.config.save().ok();
                                    },
                                ),
                            ))
                            .child(div().h(px(1.)).bg(rgb(theme::BORDER_SUBTLE)).my(px(2.)))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .child(
                                                div()
                                                    .text_size(px(13.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(rgb(theme::TEXT_PRIMARY))
                                                    .child(format!("{} games cached", cache_count)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(rgb(theme::TEXT_MUTED))
                                                    .child(format!("Last updated: {}", last_refresh)),
                                            ),
                                    )
                                    .child(icon_action_button(
                                        cx,
                                        self.model.clone(),
                                        "refresh-cache",
                                        ui_icons::REFRESH,
                                        "Refresh now",
                                        |m| {
                                            if m.refresh_rx.is_some() {
                                                m.set_notice(
                                                    "Cache refresh already running…",
                                                    false,
                                                );
                                                return;
                                            }
                                            let (tx, rx) = std::sync::mpsc::channel();
                                            m.refresh_rx = Some(rx);
                                            m.set_notice("Refreshing Discord game list…", false);
                                            std::thread::spawn(move || {
                                                let rt = tokio::runtime::Runtime::new().unwrap();
                                                let _ = tx.send(rt.block_on(fetch_games()));
                                            });
                                        },
                                    )),
                            )
                            .children((!last_seen.is_empty()).then(|| {
                                div()
                                    .p(px(10.))
                                    .rounded(px(8.))
                                    .bg(rgb(theme::BG_RAISED))
                                    .text_size(px(11.5))
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child(format!("Last scan: {}", last_seen))
                            })),
                    )
                    // Data & Rules section
                    .child(
                        section_card()
                            .child(section_title("Data & Game Rules"))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(icon_action_button(
                                        cx,
                                        self.model.clone(),
                                        "export",
                                        ui_icons::DOWNLOAD,
                                        "Export CSV",
                                        |m| {
                                            let dest = crate::config::data_dir()
                                                .join("sessions_export.csv");
                                            let path_str = dest.to_string_lossy().to_string();
                                            let res = m
                                                .storage
                                                .export_csv(&path_str)
                                                .map(|n| {
                                                    format!("Exported {} sessions to {}", n, path_str)
                                                })
                                                .unwrap_or_else(|e| format!("Export failed: {}", e));
                                            m.export_status = res;
                                        },
                                    ))
                                    .child(icon_action_button(
                                        cx,
                                        self.model.clone(),
                                        "add-game-settings",
                                        ui_icons::FOLDER,
                                        "Add game folder",
                                        |m| {
                                            start_add_game_flow(m);
                                        },
                                    )),
                            )
                            .children((!export_status.is_empty()).then(|| {
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child(export_status)
                            }))
                            .children((!rules.is_empty()).then(|| {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.))
                                    .pt(px(6.))
                                    .child(field_label("Manual folder mappings"))
                                    .children(rules.iter().map(|r| {
                                        let id = r.id;
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(10.))
                                            .px(px(12.))
                                            .py(px(8.))
                                            .rounded(px(8.))
                                            .bg(rgb(theme::BG_RAISED))
                                            .border_1()
                                            .border_color(rgb(theme::BORDER_SUBTLE))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(2.))
                                                    .flex_1()
                                                    .overflow_hidden()
                                                    .child(
                                                        div()
                                                            .text_size(px(13.))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(rgb(theme::TEXT_PRIMARY))
                                                            .truncate()
                                                            .child(r.game_name.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(11.5))
                                                            .text_color(rgb(theme::TEXT_MUTED))
                                                            .truncate()
                                                            .child(r.folder.clone()),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "remove-rule-{}",
                                                        id
                                                    )))
                                                    .size(px(28.))
                                                    .rounded(px(7.))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .flex_shrink_0()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(rgb(theme::DANGER_BG)))
                                                    .tooltip(tooltip_view("Remove rule"))
                                                    .child(svg_icon(
                                                        ui_icons::TRASH,
                                                        14.0,
                                                        theme::DANGER,
                                                    ))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.model.update(cx, |m, cx| {
                                                            m.storage.remove_rule(id).ok();
                                                            m.reload_rules();
                                                            m.reload_summaries();
                                                            cx.notify();
                                                        });
                                                    })),
                                            )
                                    }))
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_add_game(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (add_folder, add_exe, add_status, library_games) = {
            let m = self.model.read(cx);
            (
                m.add_folder.clone(),
                m.add_exe.clone(),
                m.add_status.clone(),
                m.library_games.clone(),
            )
        };
        let query = self.add_search_input.read(cx).value().trim().to_lowercase();

        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, g) in library_games.iter().enumerate() {
            if !query.is_empty() && !g.title.to_lowercase().contains(&query) {
                continue;
            }
            let folder = add_folder.clone();
            let exe = add_exe.clone();
            let rid = g.refract_id.clone();
            let gname = g.title.clone();
            let year = g.year;
            rows.push(
                div()
                    .id(SharedString::from(format!("pick-game-{}", i)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(9.))
                    .bg(rgb(theme::BG_SURFACE))
                    .border_1()
                    .border_color(rgb(theme::BORDER_SUBTLE))
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(rgb(theme::BG_HOVER))
                            .border_color(rgb(theme::ACCENT))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(theme::TEXT_PRIMARY))
                                    .child(g.title.clone()),
                            )
                            .children(year.map(|y| {
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child(format!("{}", y))
                            })),
                    )
                    .child(svg_icon(ui_icons::PLUS, 14.0, theme::TEXT_MUTED))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.model.update(cx, |m, cx| {
                            if let Err(e) =
                                m.storage.add_rule(&folder, &gname, Some(&rid), exe.as_deref())
                            {
                                m.add_status = format!("Failed to save rule: {}", e);
                                cx.notify();
                                return;
                            }
                            m.reload_rules();
                            m.reload_summaries();
                            m.set_notice(format!("Added {}", gname), false);
                            m.view = ViewMode::Home;
                            cx.notify();
                        });
                    }))
                    .into_any_element(),
            );
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(12.))
            .p(px(20.))
            .overflow_hidden()
            .children((!add_folder.is_empty()).then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(8.))
                    .bg(rgb(theme::BG_SURFACE))
                    .border_1()
                    .border_color(rgb(theme::BORDER_SUBTLE))
                    .child(svg_icon(ui_icons::FOLDER, 14.5, theme::ACCENT))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(rgb(theme::TEXT_SECONDARY))
                            .truncate()
                            .child(add_folder),
                    )
            }))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(rgb(theme::TEXT_SECONDARY))
                    .child(add_status),
            )
            .children((!library_games.is_empty()).then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(svg_icon(ui_icons::SEARCH, 14.5, theme::TEXT_MUTED))
                    .child(div().flex_1().child(self.add_search_input.clone()))
            }))
            .child(
                div()
                    .id("library-list")
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .overflow_y_scroll()
                    .flex_1()
                    .children(rows),
            )
            .into_any_element()
    }
}

fn start_add_game_flow(m: &mut AppModel) {
    if !m.has_auth {
        m.add_status = "Sign in to Refract (or save an API key) in Settings first.".into();
        m.add_folder.clear();
        m.add_exe = None;
        m.library_games.clear();
        m.view = ViewMode::AddGame;
        return;
    }
    if m.add_rx.is_some() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    m.add_rx = Some(rx);
    m.add_folder.clear();
    m.add_exe = None;
    m.library_games.clear();
    m.add_status = "Choose the game folder in the file dialog…".into();
    m.view = ViewMode::AddGame;
    let auth = m.auth.clone();
    std::thread::spawn(move || {
        let Some(folder) = rfd::FileDialog::new()
            .set_title("Choose the game folder")
            .pick_folder()
        else {
            let _ = tx.send(AddGameOutcome::Cancelled);
            return;
        };
        let folder_str = folder.to_string_lossy().to_string();
        let exe_path = icons::find_primary_exe(&folder).map(|p| p.to_string_lossy().to_string());
        let rt = tokio::runtime::Runtime::new().unwrap();
        let result = rt
            .block_on(RefractTarget::new(auth).list_games())
            .map_err(|e| e.to_string());
        let _ = tx.send(AddGameOutcome::Picked {
            folder: folder_str,
            exe_path,
            result,
        });
    });
}

fn section_card() -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .p(px(18.))
        .rounded(px(12.))
        .bg(rgb(theme::BG_SURFACE))
        .border_1()
        .border_color(rgb(theme::BORDER_SUBTLE))
}

fn section_title(text: &'static str) -> impl IntoElement {
    div()
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme::TEXT_PRIMARY))
        .child(text)
}

fn field_label(text: &'static str) -> impl IntoElement {
    div()
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(theme::TEXT_SECONDARY))
        .child(text)
}

fn setting_row(
    title: &'static str,
    subtitle: &'static str,
    control: impl IntoElement,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(theme::TEXT_PRIMARY))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(subtitle),
                ),
        )
        .child(control)
}

fn stepper_control(
    cx: &mut Context<GintokiView>,
    model: Entity<AppModel>,
    id_prefix: &'static str,
    value: String,
    on_dec: impl Fn(&mut AppModel) + 'static,
    on_inc: impl Fn(&mut AppModel) + 'static,
) -> impl IntoElement {
    let m_dec = model.clone();
    let m_inc = model;
    div()
        .flex()
        .items_center()
        .rounded(px(8.))
        .bg(rgb(theme::BG_RAISED))
        .border_1()
        .border_color(rgb(theme::BORDER_SUBTLE))
        .child(
            div()
                .id(SharedString::from(format!("{}-dec", id_prefix)))
                .size(px(30.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .rounded_l(px(7.))
                .hover(|s| s.bg(rgb(theme::BG_HOVER)))
                .child(svg_icon(ui_icons::MINUS, 13.0, theme::TEXT_SECONDARY))
                .on_click(cx.listener(move |_, _, _, cx| {
                    m_dec.update(cx, |m, cx| {
                        on_dec(m);
                        cx.notify();
                    });
                })),
        )
        .child(
            div()
                .min_w(px(40.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme::TEXT_PRIMARY))
                .child(value),
        )
        .child(
            div()
                .id(SharedString::from(format!("{}-inc", id_prefix)))
                .size(px(30.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .rounded_r(px(7.))
                .hover(|s| s.bg(rgb(theme::BG_HOVER)))
                .child(svg_icon(ui_icons::PLUS, 13.0, theme::TEXT_SECONDARY))
                .on_click(cx.listener(move |_, _, _, cx| {
                    m_inc.update(cx, |m, cx| {
                        on_inc(m);
                        cx.notify();
                    });
                })),
        )
}

fn game_icon_element(path: Option<PathBuf>, name: &str, icon_size: f32) -> AnyElement {
    let radius = (icon_size * 0.22).round().max(6.0);
    if let Some(p) = path {
        return div()
            .size(px(icon_size))
            .rounded(px(radius))
            .bg(rgb(theme::BG_RAISED))
            .border_1()
            .border_color(rgb(theme::BORDER_SUBTLE))
            .overflow_hidden()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                img(p)
                    .size(px(icon_size - 4.0))
                    .rounded(px((radius - 2.0).max(4.0)))
                    .with_fallback({
                        let n = name.to_string();
                        move || monogram_badge(&n, icon_size)
                    }),
            )
            .into_any_element();
    }
    monogram_badge(name, icon_size)
}

fn game_title_link(
    cx: &mut Context<GintokiView>,
    id: impl Into<ElementId>,
    name: String,
    url: String,
    size: f32,
    weight: FontWeight,
) -> AnyElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(4.))
        .cursor_pointer()
        .text_size(px(size))
        .font_weight(weight)
        .text_color(rgb(theme::TEXT_PRIMARY))
        .truncate()
        .hover(|s| s.text_color(rgb(theme::ACCENT)))
        .child(name)
        .child(svg_icon(ui_icons::CHEVRON_RIGHT, 12.0, theme::TEXT_MUTED))
        .on_click(cx.listener(move |_, _, _, cx| {
            let url = url.clone();
            let _ = open::that(&url);
            cx.notify();
        }))
        .into_any_element()
}

fn game_cover_element(path: PathBuf, name: &str, w: f32, h: f32) -> AnyElement {
    div()
        .w(px(w))
        .h(px(h))
        .rounded(px(6.))
        .overflow_hidden()
        .flex_shrink_0()
        .bg(rgb(theme::BG_RAISED))
        .border_1()
        .border_color(rgb(theme::BORDER_SUBTLE))
        .child(
            img(path)
                .w(px(w))
                .h(px(h))
                .with_fallback({
                    let n = name.to_string();
                    move || monogram_badge(&n, w)
                }),
        )
        .into_any_element()
}

fn monogram_badge(name: &str, icon_size: f32) -> AnyElement {
    let initial = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string());
    let radius = (icon_size * 0.22).round().max(6.0);
    div()
        .size(px(icon_size))
        .rounded(px(radius))
        .flex_shrink_0()
        .bg(rgb(theme::ACCENT_TINT))
        .border_1()
        .border_color(rgb(0x27405c))
        .flex()
        .items_center()
        .justify_center()
        .text_color(rgb(theme::ACCENT))
        .font_weight(FontWeight::BOLD)
        .text_size(px((icon_size * 0.38).round()))
        .child(initial)
        .into_any_element()
}

fn action_button(
    cx: &mut Context<GintokiView>,
    model: Entity<AppModel>,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&mut AppModel) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px(px(12.))
        .h(px(34.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .bg(rgb(theme::BG_RAISED))
        .border_1()
        .border_color(rgb(theme::BORDER_STRONG))
        .hover(|s| s.bg(rgb(theme::BG_HOVER)))
        .cursor_pointer()
        .text_color(rgb(theme::TEXT_PRIMARY))
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .child(label.into())
        .on_click(cx.listener(move |_, _, _, cx| {
            model.update(cx, |m, cx| {
                on_click(m);
                cx.notify();
            });
        }))
}

fn icon_action_button(
    cx: &mut Context<GintokiView>,
    model: Entity<AppModel>,
    id: impl Into<ElementId>,
    icon: &'static [u8],
    label: impl Into<SharedString>,
    on_click: impl Fn(&mut AppModel) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px(px(12.))
        .h(px(34.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(8.))
        .bg(rgb(theme::BG_RAISED))
        .border_1()
        .border_color(rgb(theme::BORDER_STRONG))
        .hover(|s| s.bg(rgb(theme::BG_HOVER)))
        .cursor_pointer()
        .text_color(rgb(theme::TEXT_PRIMARY))
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .child(svg_icon(icon, 14.0, theme::TEXT_SECONDARY))
        .child(label.into())
        .on_click(cx.listener(move |_, _, _, cx| {
            model.update(cx, |m, cx| {
                on_click(m);
                cx.notify();
            });
        }))
}

fn main() {
    // Ensure logo is available in data dir for gpui img loading
    let logo_dest = crate::config::data_dir().join("gintoki_logo.png");
    if !logo_dest.exists() {
        let _ = std::fs::write(&logo_dest, LOGO_BYTES);
    }

    let (sync_tx, sync_rx_worker) = std::sync::mpsc::channel::<SyncRequest>();
    let (sync_result_tx, sync_rx) = std::sync::mpsc::channel::<SyncResult>();

    gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            use text_input::{
                Backspace, Copy, Cut, Delete, End, Home, Left, Paste, Right, SelectAll, SelectLeft,
                SelectRight,
            };
            cx.bind_keys([
                KeyBinding::new("backspace", Backspace, None),
                KeyBinding::new("delete", Delete, None),
                KeyBinding::new("left", Left, None),
                KeyBinding::new("right", Right, None),
                KeyBinding::new("shift-left", SelectLeft, None),
                KeyBinding::new("shift-right", SelectRight, None),
                KeyBinding::new("ctrl-a", SelectAll, None),
                KeyBinding::new("cmd-a", SelectAll, None),
                KeyBinding::new("ctrl-v", Paste, None),
                KeyBinding::new("cmd-v", Paste, None),
                KeyBinding::new("ctrl-c", Copy, None),
                KeyBinding::new("cmd-c", Copy, None),
                KeyBinding::new("ctrl-x", Cut, None),
                KeyBinding::new("cmd-x", Cut, None),
                KeyBinding::new("home", Home, None),
                KeyBinding::new("end", End, None),
            ]);

            let (meta_tx, meta_rx) = std::sync::mpsc::channel::<GameMetaUpdate>();
            let model = cx.new(|_| AppModel::new(sync_tx, sync_rx, meta_tx, meta_rx));
            let worker_auth = model.read(cx).auth.clone();
            // Background sync worker shares the exact same RefractAuth store as AppModel
            // so rotated OAuth tokens and sign-in/sign-out updates stay in sync.
            std::thread::spawn(move || {
                let rt = tokio::runtime::Runtime::new().unwrap();
                let target = RefractTarget::new(worker_auth);
                while let Ok(req) = sync_rx_worker.recv() {
                    let res = rt.block_on(async {
                        let ctx = GameContext {
                            discord_id: req.game_key.clone(),
                            name: req.game_name.clone(),
                            steam_ids: req.steam_ids.clone(),
                            refract_id: req.refract_id.clone(),
                        };
                        let Some(tid) = target.find_game(&ctx).await? else {
                            return Ok::<_, anyhow::Error>(
                                "Game not found in Refract catalogue".to_string(),
                            );
                        };
                        match target.lookup_library(&tid).await? {
                            LibraryLookup::NotInLibrary => {
                                Ok("Game not in Refract library (left untouched)".to_string())
                            }
                            LibraryLookup::InLibrary(play_state) => {
                                let (current_mins, platform_ids, first_entry) = match play_state {
                                    Some(ps) => (ps.playtime_minutes, Some(ps.platform_ids), false),
                                    None => (0, None, true),
                                };
                                let new_total = current_mins.saturating_add(req.minutes);
                                target
                                    .update_playtime(&tid, new_total, platform_ids, first_entry)
                                    .await?;
                                Ok(format!("Synced {}m (total {}m)", req.minutes, new_total))
                            }
                        }
                    });
                    let (success, auth_expired, message) = match res {
                        Ok(msg) => (true, false, msg),
                        Err(e) => {
                            let expired = e.downcast_ref::<AuthExpiredError>().is_some();
                            (false, expired, e.to_string())
                        }
                    };
                    let _ = sync_result_tx.send(SyncResult {
                        session_id: req.session_id,
                        target: "refract".to_string(),
                        success,
                        auth_expired,
                        message,
                    });
                }
            });
            let model_for_view = model.clone();
            let bounds = Bounds::centered(None, size(px(880.0), px(620.0)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(540.0), px(460.0))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Gintoki".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |_, cx| cx.new(|cx| GintokiView::new(model_for_view.clone(), cx)),
            )
            .detach_and_log_err(cx);
            cx.activate(true);

            // Finalize active session on app quit
            let model_quit = model.clone();
            cx.on_app_quit(move |app| {
                model_quit.update(app, |m, _| {
                    m.finalize_active(true);
                });
                async {}
            })
            .detach();

            let model_clone = model.clone();
            cx.spawn(async move |cx| {
                let mut sys = System::new_all();
                let mut last_scan: Option<Instant> = None;
                let mut last_tick = Instant::now();
                loop {
                    #[cfg(windows)]
                    if winmenu::take_settings_request() {
                        let _ = cx.update(|app| {
                            model_clone.update(app, |m, cx| {
                                m.view = ViewMode::Settings;
                                cx.notify();
                            });
                            app.activate(true);
                        });
                    }
                    #[cfg(windows)]
                    if winmenu::take_quit_request() {
                        let _ = cx.update(|app| {
                            app.quit();
                        });
                    }

                    // 1-second tick for live timer & checkpoints
                    if last_tick.elapsed() >= Duration::from_secs(1) {
                        last_tick = Instant::now();
                        let _ = cx.update(|app| {
                            model_clone.update(app, |m, cx| {
                                m.tick_active();
                                cx.notify();
                            });
                        });
                    }

                    // Process worker results & login flows
                    let _ = cx.update(|app| {
                        model_clone.update(app, |m, cx| {
                            let mut changed = false;
                            // Sync results
                            while let Ok(res) = m.sync_rx.try_recv() {
                                if res.success {
                                    let _ = m.storage.mark_synced(res.session_id, &res.target);
                                    m.set_notice(format!("Refract: {}", res.message), false);
                                } else if res.auth_expired {
                                    m.has_auth = false;
                                    m.signed_in = "Session expired — sign in again".into();
                                    m.set_auth_expired_notice(
                                        "Refract session expired — sign in again to sync.",
                                    );
                                } else {
                                    m.set_notice(format!("Refract sync error: {}", res.message), true);
                                }
                                m.reload_summaries();
                                changed = true;
                            }
                            // Add game outcome
                            if let Some(rx) = &m.add_rx {
                                match rx.try_recv() {
                                    Ok(AddGameOutcome::Cancelled) => {
                                        m.add_rx = None;
                                        if m.library_games.is_empty() {
                                            m.view = ViewMode::Home;
                                        }
                                        changed = true;
                                    }
                                    Ok(AddGameOutcome::Picked {
                                        folder,
                                        exe_path,
                                        result,
                                    }) => {
                                        m.add_rx = None;
                                        m.add_folder = folder;
                                        m.add_exe = exe_path;
                                        match result {
                                            Ok(games) => {
                                                m.add_status = format!(
                                                    "Pick the Refract game matching this folder ({} in library).",
                                                    games.len()
                                                );
                                                m.library_games = games;
                                            }
                                            Err(e) => {
                                                m.library_games.clear();
                                                m.add_status = format!(
                                                    "Failed to load Refract library: {}",
                                                    e
                                                );
                                            }
                                        }
                                        changed = true;
                                    }
                                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                        m.add_rx = None;
                                        m.add_status = "Folder selection failed.".into();
                                        changed = true;
                                    }
                                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                                }
                            }
                            // Cache refresh
                            if let Some(rx) = &m.refresh_rx {
                                match rx.try_recv() {
                                    Ok(Ok(games)) => {
                                        m.refresh_rx = None;
                                        match m.cache.apply_fetched(games, &mut m.config) {
                                            Ok(_) => {
                                                m.set_notice(
                                                    format!(
                                                        "Discord cache refreshed ({} games)",
                                                        m.cache.games.len()
                                                    ),
                                                    false,
                                                );
                                            }
                                            Err(e) => {
                                                m.set_notice(
                                                    format!("Cache refresh failed: {}", e),
                                                    true,
                                                );
                                            }
                                        }
                                        changed = true;
                                    }
                                    Ok(Err(e)) => {
                                        m.refresh_rx = None;
                                        m.set_notice(format!("Cache refresh failed: {}", e), true);
                                        changed = true;
                                    }
                                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                        m.refresh_rx = None;
                                        m.set_notice("Cache refresh failed.", true);
                                        changed = true;
                                    }
                                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                                }
                            }
                            // Device code start
                            if let Some(rx) = &m.device_rx {
                                match rx.try_recv() {
                                    Ok(Ok(d)) => {
                                        m.device_rx = None;
                                        m.login_status = format!(
                                            "Open {} and enter code {}. Waiting for approval…",
                                            d.verification_uri, d.user_code
                                        );
                                        let _ = open::that(&d.verification_uri);
                                        let cid = m.client_id.clone();
                                        m.device = Some(DevicePending {
                                            device_code: d.device_code,
                                            user_code: d.user_code,
                                            verification_uri: d.verification_uri,
                                            interval: d.interval,
                                            next_poll: Instant::now()
                                                + Duration::from_secs(d.interval),
                                            expires_at: Instant::now()
                                                + Duration::from_secs(d.expires_in),
                                            client_id: cid,
                                        });
                                        changed = true;
                                    }
                                    Ok(Err(e)) => {
                                        m.device_rx = None;
                                        m.login_status = format!("Device login failed: {}", e);
                                        changed = true;
                                    }
                                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                        m.device_rx = None;
                                        m.login_status = "Device login failed.".into();
                                        changed = true;
                                    }
                                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                                }
                            }
                            // PKCE
                            if let Some(rx) = &m.pkce_rx {
                                match rx.try_recv() {
                                    Ok(Ok(tokens)) => {
                                        m.pkce_rx = None;
                                        m.apply_tokens(tokens);
                                        m.login_status =
                                            format!("Signed in via browser. {}", m.signed_in);
                                        changed = true;
                                    }
                                    Ok(Err(e)) => {
                                        m.pkce_rx = None;
                                        m.login_status = format!("Browser sign-in failed: {}", e);
                                        changed = true;
                                    }
                                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                        m.pkce_rx = None;
                                        m.login_status =
                                            "Browser sign-in failed (worker stopped).".into();
                                        changed = true;
                                    }
                                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                                }
                            }
                            // Device poll
                            if let Some(d) = &m.device {
                                if Instant::now() >= d.expires_at {
                                    m.device = None;
                                    m.login_status = "Device code expired. Start again.".into();
                                    changed = true;
                                } else if Instant::now() >= d.next_poll {
                                    let cid = d.client_id.clone();
                                    let code = d.device_code.clone();
                                    let interval = d.interval;
                                    let rt = AppModel::rt();
                                    match rt.block_on(device_poll(&cid, &code)) {
                                        Ok(DevicePoll::Done(tokens)) => {
                                            m.device = None;
                                            m.apply_tokens(tokens);
                                            m.login_status = format!(
                                                "Signed in via device code. {}",
                                                m.signed_in
                                            );
                                            changed = true;
                                        }
                                        Ok(DevicePoll::Pending) => {
                                            if let Some(d) = &mut m.device {
                                                d.next_poll =
                                                    Instant::now() + Duration::from_secs(interval);
                                            }
                                        }
                                        Ok(DevicePoll::SlowDown(s)) => {
                                            if let Some(d) = &mut m.device {
                                                d.interval = s;
                                                d.next_poll =
                                                    Instant::now() + Duration::from_secs(s);
                                            }
                                        }
                                        Ok(DevicePoll::Failed(e)) => {
                                            m.device = None;
                                            m.login_status =
                                                format!("Device sign-in failed: {}", e);
                                            changed = true;
                                        }
                                        Err(e) => {
                                            if let Some(d) = &mut m.device {
                                                d.next_poll = Instant::now()
                                                    + Duration::from_secs(interval.max(5));
                                            }
                                            m.login_status = format!("Device poll error: {}", e);
                                            changed = true;
                                        }
                                    }
                                }
                            }
                            if changed {
                                cx.notify();
                            }
                        });
                    });

                    // Process scan
                    let interval_secs =
                        cx.update(|app| model_clone.read(app).config.poll_interval_secs.max(1));
                    let due = last_scan
                        .map(|t| t.elapsed() >= Duration::from_secs(interval_secs))
                        .unwrap_or(true);
                    if due {
                        last_scan = Some(Instant::now());
                        sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
                        let mut running: Vec<(String, Option<String>)> = Vec::new();
                        for proc in sys.processes().values() {
                            let name = proc.name().to_string_lossy().to_string();
                            if name.eq_ignore_ascii_case("gintoki.exe") {
                                continue;
                            }
                            let path = proc.exe().and_then(|p| p.to_str()).map(|s| s.to_string());
                            running.push((name, path));
                        }
                        let _ = cx.update(|app| {
                            model_clone.update(app, |m, cx| {
                                let mut matched: Option<MatchInfo> = None;
                                let mut match_note: Option<String> = None;
                                let mut skipped_note: Option<String> = None;
                                let mut unmatched: Vec<String> = Vec::new();
                                for (name, path) in &running {
                                    match m.match_process(name, path.as_deref()) {
                                        Some(Ok(info)) => {
                                            match_note = Some(format!(
                                                "{} -> {} [{}]",
                                                name, info.name, info.reason
                                            ));
                                            matched = Some(info);
                                            break;
                                        }
                                        Some(Err(note)) => {
                                            if skipped_note.is_none() {
                                                skipped_note = Some(note);
                                            }
                                        }
                                        None => {
                                            if unmatched.len() < 6
                                                && !unmatched
                                                    .iter()
                                                    .any(|u| u.eq_ignore_ascii_case(name))
                                            {
                                                let entry = match path {
                                                    Some(p) => format!("{} ({})", name, p),
                                                    None => name.clone(),
                                                };
                                                unmatched.push(entry);
                                            }
                                        }
                                    }
                                }
                                m.last_seen = match match_note {
                                    Some(note) => note,
                                    None => match skipped_note {
                                        Some(note) => note,
                                        None => {
                                            if running.is_empty() {
                                                "no processes".to_string()
                                            } else {
                                                format!(
                                                    "no match ({} processes, e.g. {})",
                                                    running.len(),
                                                    unmatched.join(", ")
                                                )
                                            }
                                        }
                                    },
                                };

                                m.last_matched = matched.clone();

                                // If the user explicitly stopped a game, wait until it exits before
                                // clearing suppression so polling doesn't immediately restart it.
                                if let Some(ref sup_key) = m.suppressed_game_key {
                                    if matched.as_ref().is_none_or(|info| &info.id != sup_key) {
                                        m.suppressed_game_key = None;
                                        m.suppressed_game_name = None;
                                    }
                                }

                                let current_key = m.active.as_ref().map(|a| a.game_key.clone());
                                match (matched, current_key) {
                                    (Some(info), Some(key)) if info.id == key => {
                                        // Same game is still running: preserve manual pause state!
                                    }
                                    (Some(info), Some(_)) => {
                                        // Switched to a different game
                                        m.finalize_active(true);
                                        m.suppressed_game_key = None;
                                        m.suppressed_game_name = None;
                                        let name = info.name.clone();
                                        m.start_active(info);
                                        m.set_notice(format!("Tracking {}", name), false);
                                    }
                                    (Some(info), None) => {
                                        if m.suppressed_game_key.as_deref()
                                            != Some(info.id.as_str())
                                        {
                                            let name = info.name.clone();
                                            m.start_active(info);
                                            m.set_notice(format!("Tracking {}", name), false);
                                        }
                                    }
                                    (None, Some(_)) => {
                                        // Game exited
                                        m.finalize_active(true);
                                        m.set_notice("Game closed. Session saved.", false);
                                    }
                                    (None, None) => {}
                                }
                                cx.notify();
                            });
                        });
                    }

                    cx.background_executor()
                        .timer(Duration::from_millis(150))
                        .await;
                }
            })
            .detach();
        });
}
