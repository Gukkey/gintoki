mod auth;
mod config;
mod discord_cache;
mod icons;
mod storage;
mod sync;
mod text_input;

use crate::auth::{
    AuthStore, DevicePoll, DeviceStart, OAuthTokens, RefractAuth, device_poll, device_start,
    pkce_login_blocking, redirect_uri,
};
use crate::config::Config;
use crate::discord_cache::{DiscordCache, DiscordGame, MatchVia, ProcessMatch, fetch_games};
use crate::storage::{GameRule, GameSummary, PendingSync, SessionLog, Storage};
use crate::sync::refract::{LibraryGame, RefractTarget};
use crate::sync::{GameContext, LibraryLookup, SyncTarget, TargetGameId};
use crate::text_input::TextInput;
use gpui::*;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};
use sysinfo::System;

const LOGO_BYTES: &[u8] = include_bytes!("../assets/gintoki_logo.png");

#[cfg(windows)]
mod winmenu {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const SETTINGS_CMD: usize = 0x0010;
    static SETTINGS_REQUESTED: AtomicBool = AtomicBool::new(false);
    static OLD_PROC: AtomicIsize = AtomicIsize::new(0);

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
            let old = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, subclass_proc as isize);
            if old != 0 {
                OLD_PROC.store(old, Ordering::SeqCst);
            }
        }
        let _ = crate::icons::set_window_icon_from_png(win32.hwnd.get(), crate::LOGO_BYTES);
    }

    pub fn take_settings_request() -> bool {
        SETTINGS_REQUESTED.swap(false, Ordering::SeqCst)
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
    started_at: String,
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
    message: String,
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
    summaries: Vec<GameSummary>,
    selected_game: Option<GameSummary>,
    selected_logs: Vec<SessionLog>,

    rules: Vec<GameRule>,
    add_folder: String,
    add_exe: Option<String>,
    library_games: Vec<LibraryGame>,
    add_status: String,
    export_status: String,
    status_msg: String,
    last_seen: String,

    pkce_rx: Option<Receiver<anyhow::Result<OAuthTokens>>>,
    device: Option<DevicePending>,
    device_rx: Option<Receiver<anyhow::Result<DeviceStart>>>,
    add_rx: Option<Receiver<AddGameOutcome>>,
    refresh_rx: Option<Receiver<anyhow::Result<Vec<DiscordGame>>>>,

    sync_tx: Sender<SyncRequest>,
    sync_rx: Receiver<SyncResult>,
    icon_cache: std::collections::HashMap<String, Option<PathBuf>>,
}

impl AppModel {
    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Runtime::new().unwrap()
    }

    fn new(sync_tx: Sender<SyncRequest>, sync_rx: Receiver<SyncResult>) -> Self {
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
            summaries: Vec::new(),
            selected_game: None,
            selected_logs: Vec::new(),
            rules: Vec::new(),
            add_folder: String::new(),
            add_exe: None,
            library_games: Vec::new(),
            add_status: String::new(),
            export_status: String::new(),
            status_msg: "Ready".into(),
            last_seen: String::new(),
            pkce_rx: None,
            device: None,
            device_rx: None,
            add_rx: None,
            refresh_rx: None,
            sync_tx,
            sync_rx,
            icon_cache: std::collections::HashMap::new(),
        };
        model.reload_rules();
        model.reload_summaries();
        model.resume_open_session();
        model.queue_pending_syncs();
        model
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
            }
        }
    }

    fn resume_open_session(&mut self) {
        if let Ok(Some((id, key, name, started_at, secs, exe_path, refract_id))) =
            self.storage.open_session()
        {
            let steam_ids = Vec::new(); // TODO: implement DiscordCache::lookup_steam_ids(&key) if needed
            self.active = Some(ActiveGame {
                session_id: id,
                game_key: key,
                name,
                steam_ids,
                refract_id,
                exe_path,
                started_at,
                accumulated_secs: secs as u64,
                last_tick: Instant::now(),
                paused: false,
            });
            self.status_msg = "Resumed active session".into();
        }
    }

    fn queue_pending_syncs(&mut self) {
        if !self.has_auth {
            return;
        }
        let cache = &self.cache;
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
                Some(Err(format!("{} → skipped (path unavailable)", name)))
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
                started_at: now_str,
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
                self.status_msg = format!("Resumed tracking {}", act.name);
            } else {
                act.accumulated_secs += act.last_tick.elapsed().as_secs();
                act.paused = true;
                let now_str = chrono::Utc::now().to_rfc3339();
                let _ = self.storage.checkpoint_session(
                    act.session_id,
                    act.accumulated_secs as i64,
                    &now_str,
                );
                if act.accumulated_secs >= 60 && self.has_auth {
                    let _ = self.sync_tx.send(SyncRequest {
                        session_id: act.session_id,
                        game_key: act.game_key.clone(),
                        game_name: act.name.clone(),
                        minutes: (act.accumulated_secs / 60) as u32,
                        refract_id: act.refract_id.clone(),
                        steam_ids: act.steam_ids.clone(),
                    });
                }
                self.status_msg = format!("Paused tracking {}", act.name);
                self.reload_summaries();
            }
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

    fn icon_for(
        &mut self,
        key: &str,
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
}

struct GintokiView {
    model: Entity<AppModel>,
    menu_installed: bool,
    key_input: Entity<TextInput>,
    client_input: Entity<TextInput>,
    port_input: Entity<TextInput>,
}

impl GintokiView {
    fn new(model: Entity<AppModel>, cx: &mut Context<Self>) -> Self {
        let (client_id, port) = {
            let m = model.read(cx);
            (m.client_id.clone(), m.loopback_port)
        };
        let key_input = cx.new(|cx| TextInput::new("rfk_... personal API key", true, cx));
        let client_input = cx
            .new(|cx| TextInput::new_with_value("Refract OAuth client id", false, &client_id, cx));
        let port_input =
            cx.new(|cx| TextInput::new_with_value("Loopback port", false, &port.to_string(), cx));
        cx.observe(&key_input, |_, _, cx| cx.notify()).detach();
        cx.observe(&client_input, |_, _, cx| cx.notify()).detach();
        cx.observe(&port_input, |_, _, cx| cx.notify()).detach();
        Self {
            model,
            menu_installed: false,
            key_input,
            client_input,
            port_input,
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
    if mins >= 60 {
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
            .format("%b %d, %Y  %H:%M")
            .to_string()
    } else {
        iso.to_string()
    }
}

impl Render for GintokiView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.menu_installed {
            #[cfg(windows)]
            winmenu::install_from_window(window);
            self.menu_installed = true;
        }

        let view = self.model.read(cx).view;

        // Top bar
        let top_bar = div()
            .flex()
            .items_center()
            .justify_between()
            .px_4()
            .py_3()
            .bg(rgb(0x181825))
            .border_b_1()
            .border_color(rgb(0x313244))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        img(PathBuf::from(
                            crate::config::data_dir().join("gintoki_logo.png"),
                        ))
                        .size(px(32.0))
                        .with_fallback(|| {
                            div()
                                .size(px(32.0))
                                .rounded_md()
                                .bg(rgb(0x89b4fa))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(rgb(0x11111b))
                                .text_sm()
                                .child("G")
                                .into_any_element()
                        }),
                    )
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(0xcdd6f4))
                            .child("Gintoki"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(tab_button(
                        cx,
                        self.model.clone(),
                        "tab-home",
                        "Home",
                        view == ViewMode::Home || view == ViewMode::AddGame,
                        |m| m.view = ViewMode::Home,
                    ))
                    .child(tab_button(
                        cx,
                        self.model.clone(),
                        "tab-settings",
                        "Settings",
                        view == ViewMode::Settings,
                        |m| m.view = ViewMode::Settings,
                    )),
            );

        let content = match view {
            ViewMode::Settings => self.render_settings(cx),
            ViewMode::AddGame => self.render_add_game(cx),
            ViewMode::Home => self.render_home(cx),
        };

        let mut root = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(0x1e1e2e))
            .text_color(rgb(0xcdd6f4))
            .child(top_bar)
            .child(content);

        // Modal overlay for session logs
        let selected = self.model.read(cx).selected_game.clone();
        if let Some(game) = selected {
            let logs = self.model.read(cx).selected_logs.clone();
            let total_mins = game.total_minutes;
            let icon_path = self.model.update(cx, |m, _| {
                m.icon_for(&game.key, game.exe_path.as_deref(), game.folder.as_deref())
            });
            let modal = div()
                .id("logs-modal")
                .flex()
                .flex_col()
                .w(px(520.0))
                .max_h(px(440.0))
                .bg(rgb(0x181825))
                .border_1()
                .border_color(rgb(0x45475a))
                .rounded_xl()
                .shadow_lg()
                .p_5()
                .gap_4()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.model.update(cx, |m, cx| {
                        m.selected_game = None;
                        m.selected_logs.clear();
                        cx.notify();
                    });
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(game_icon_element(icon_path, &game.name, 40.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .text_lg()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(game.name.clone()),
                                        )
                                        .child(div().text_sm().text_color(rgb(0xa6adc8)).child(
                                            format!(
                                                "{} total  •  {} sessions",
                                                format_minutes(total_mins),
                                                logs.len()
                                            ),
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .id("close-modal")
                                .cursor_pointer()
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .hover(|s| s.bg(rgb(0x313244)))
                                .child("✕")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.model.update(cx, |m, cx| {
                                        m.selected_game = None;
                                        m.selected_logs.clear();
                                        cx.notify();
                                    });
                                })),
                        ),
                )
                .child(div().h(px(1.0)).bg(rgb(0x313244)))
                .child(
                    div()
                        .id("logs-scroll")
                        .flex()
                        .flex_col()
                        .gap_2()
                        .overflow_y_scroll()
                        .flex_1()
                        .children({
                            let mut rows: Vec<AnyElement> = Vec::new();
                            if logs.is_empty() {
                                rows.push(
                                    div()
                                        .py_4()
                                        .text_color(rgb(0xa6adc8))
                                        .text_sm()
                                        .child("No sessions recorded yet.")
                                        .into_any_element(),
                                );
                            }
                            for log in &logs {
                                let duration_str = if log.seconds > 0 {
                                    format_duration(log.seconds as u64)
                                } else {
                                    format_minutes(log.minutes)
                                };
                                let sync_badge = if log.is_open {
                                    "Live".to_string()
                                } else if log.synced_targets.contains("refract") {
                                    "Synced to Refract".to_string()
                                } else if log.minutes >= 1 {
                                    "Local".to_string()
                                } else {
                                    "< 1m".to_string()
                                };
                                rows.push(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .p_3()
                                        .rounded_lg()
                                        .bg(rgb(0x1e1e2e))
                                        .border_1()
                                        .border_color(rgb(0x313244))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .child(format_datetime(&log.started_at)),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(rgb(0xa6adc8))
                                                        .child(format!(
                                                            "Duration: {}",
                                                            duration_str
                                                        )),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .px_2()
                                                .py_1()
                                                .rounded_md()
                                                .bg(if log.is_open {
                                                    rgb(0x313244)
                                                } else if log.synced_targets.contains("refract") {
                                                    rgb(0x1e3a2f)
                                                } else {
                                                    rgb(0x313244)
                                                })
                                                .text_color(
                                                    if log.synced_targets.contains("refract") {
                                                        rgb(0xa6e3a1)
                                                    } else {
                                                        rgb(0xcdd6f4)
                                                    },
                                                )
                                                .child(sync_badge),
                                        )
                                        .into_any_element(),
                                );
                            }
                            rows
                        }),
                );

            root = root.child(
                deferred(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgba(0x11111b99))
                        .child(modal),
                )
                .priority(10),
            );
        }

        root.into_any_element()
    }
}

impl GintokiView {
    fn render_home(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (summaries, active_info, status_msg, last_seen) = {
            let m = self.model.read(cx);
            let act = m.active.as_ref().map(|a| {
                (
                    a.name.clone(),
                    a.live_secs(),
                    a.paused,
                    a.game_key.clone(),
                    a.exe_path.clone(),
                )
            });
            (
                m.summaries.clone(),
                act,
                m.status_msg.clone(),
                m.last_seen.clone(),
            )
        };

        let mut list_rows: Vec<AnyElement> = Vec::new();
        for game in &summaries {
            let icon_path = self.model.update(cx, |m, _| {
                m.icon_for(&game.key, game.exe_path.as_deref(), game.folder.as_deref())
            });
            let is_active = active_info.as_ref().is_some_and(|a| a.3 == game.key);
            let total_str = if is_active {
                if let Some(ref a) = active_info {
                    format_duration(a.1)
                } else {
                    format_minutes(game.total_minutes)
                }
            } else {
                format_minutes(game.total_minutes)
            };
            let last_str = if game.last_played_at.is_empty() {
                "Added manually".to_string()
            } else {
                format!("Last played {}", format_datetime(&game.last_played_at))
            };
            let g_key = game.key.clone();
            let g_name = game.name.clone();
            list_rows.push(
                div()
                    .id(SharedString::from(format!("game-row-{}", game.key)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_3()
                    .rounded_lg()
                    .bg(if is_active {
                        rgb(0x2a2b3c)
                    } else {
                        rgb(0x181825)
                    })
                    .border_1()
                    .border_color(if is_active {
                        rgb(0x89b4fa)
                    } else {
                        rgb(0x313244)
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0x2a2b3c)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.model.update(cx, |m, cx| {
                            if let Some(g) = m.summaries.iter().find(|s| s.key == g_key) {
                                m.selected_logs = m
                                    .storage
                                    .sessions_for_game(&g.key, &g.name)
                                    .unwrap_or_default();
                                m.selected_game = Some(g.clone());
                                cx.notify();
                            }
                        });
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(game_icon_element(icon_path, &game.name, 36.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(game.name.clone()),
                                    )
                                    .child(
                                        div().text_xs().text_color(rgb(0xa6adc8)).child(last_str),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(if is_active {
                                        rgb(0x89b4fa)
                                    } else {
                                        rgb(0xcdd6f4)
                                    })
                                    .child(total_str),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0xa6adc8))
                                    .child(format!("{} sessions", game.session_count)),
                            ),
                    )
                    .into_any_element(),
            );
        }

        if list_rows.is_empty() {
            list_rows.push(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .py_12()
                    .gap_3()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0xa6adc8))
                            .child("No games tracked yet"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(0x6c7086))
                            .child("Start a game or click '+ Add game' below to add one manually."),
                    )
                    .into_any_element(),
            );
        }

        // Bottom bar
        let bottom_bar = if let Some((name, secs, paused, key, exe_path)) = active_info {
            let icon_path = self
                .model
                .update(cx, |m, _| m.icon_for(&key, exe_path.as_deref(), None));
            div()
                .flex()
                .items_center()
                .justify_center()
                .px_0()
                .gap_3()
                .py_3()
                .bg(rgb(0x181825))
                .border_t_1()
                .border_color(rgb(0x313244))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(game_icon_element(icon_path, &name, 32.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(if paused {
                                            rgb(0xf9e2af)
                                        } else {
                                            rgb(0xa6e3a1)
                                        })
                                        .child(if paused {
                                            format!("Paused  •  {}", format_duration(secs))
                                        } else {
                                            format!("Playing  •  {}", format_duration(secs))
                                        }),
                                ),
                        ),
                )
                .child(
                    div()
                        .id("pause-btn")
                        .px_4()
                        .py_2()
                        .rounded_lg()
                        .bg(if paused { rgb(0x89b4fa) } else { rgb(0x313244) })
                        .text_color(if paused { rgb(0x11111b) } else { rgb(0xcdd6f4) })
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_sm()
                        .cursor_pointer()
                        .hover(|s| s.bg(if paused { rgb(0xb4befe) } else { rgb(0x45475a) }))
                        .child(if paused { "▶ Resume" } else { "⏸ Pause" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |m, cx| {
                                m.toggle_pause();
                                cx.notify();
                            });
                        })),
                )
        } else {
            div()
                .flex()
                .items_center()
                .justify_center()
                .px_4()
                .py_3()
                .bg(rgb(0x181825))
                .border_t_1()
                .border_color(rgb(0x313244))
                .child(
                    div()
                        .id("add-game-btn")
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_5()
                        .py_2()
                        .rounded_lg()
                        .bg(rgb(0x89b4fa))
                        .text_color(rgb(0x11111b))
                        .font_weight(FontWeight::BOLD)
                        .text_sm()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(0xb4befe)))
                        .child("+ Add game")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |m, cx| {
                                start_add_game_flow(m);
                                cx.notify();
                            });
                        })),
                )
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .overflow_hidden()
            .child(
                div()
                    .id("home-list")
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .overflow_y_scroll()
                    .flex_1()
                    .children(list_rows),
            )
            .child(
                div()
                    .px_4()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(0x6c7086))
                    .child(format!("{}  |  {}", status_msg, last_seen)),
            )
            .child(bottom_bar)
            .into_any_element()
    }

    fn render_settings(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (
            signed_in,
            login_status,
            loopback_port,
            device_info,
            days,
            poll_secs,
            cache_count,
            last_refresh,
            export_status,
            rules,
        ) = {
            let m = self.model.read(cx);
            (
                m.signed_in.clone(),
                m.login_status.clone(),
                m.loopback_port,
                m.device
                    .as_ref()
                    .map(|d| format!("Code: {}  —  {}", d.user_code, d.verification_uri)),
                m.config.discord_refresh_days,
                m.config.poll_interval_secs,
                m.cache.games.len(),
                m.config
                    .last_discord_refresh
                    .clone()
                    .unwrap_or_else(|| "never".into()),
                m.export_status.clone(),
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
            .gap_4()
            .p_5()
            .overflow_y_scroll()
            .flex_1()
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .child("Settings"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .rounded_xl()
                    .bg(rgb(0x181825))
                    .border_1()
                    .border_color(rgb(0x313244))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Refract Account"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(0xa6adc8))
                            .child(format!("Status: {}", signed_in)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x6c7086))
                            .child(format!("OAuth redirect URI to register: {}", redirect)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().w(px(360.0)).child(self.key_input.clone()))
                            .child(action_button(
                                cx,
                                self.model.clone(),
                                "save-key",
                                "Save API key",
                                {
                                    let key_value = key_value.clone();
                                    move |m| {
                                        let k = key_value.trim().to_string();
                                        if k.is_empty() {
                                            m.login_status =
                                                "Enter a personal API key first.".into();
                                        } else if !k.starts_with("rfk_") {
                                            m.login_status = "API key must start with rfk_".into();
                                        } else {
                                            m.set_auth(Some(k), None);
                                            m.login_status =
                                                format!("API key saved. {}", m.signed_in);
                                        }
                                    }
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().w(px(220.0)).child(self.client_input.clone()))
                            .child(div().w(px(90.0)).child(self.port_input.clone()))
                            .child(action_button(
                                cx,
                                self.model.clone(),
                                "save-oauth",
                                "Save OAuth settings",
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
                                            m.login_status = "Loopback port must be >= 1024".into();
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
                            .gap_2()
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
                                                "Set a valid loopback port and client id first."
                                                    .into();
                                            return;
                                        };
                                        if cid.is_empty() {
                                            m.login_status =
                                                "Set your Refract OAuth client id first.".into();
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
                                        m.login_status = format!(
                                            "Waiting for approval in browser… Redirect URI: {}",
                                            redirect_uri(port)
                                        );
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
                                "Sign in with device code",
                                {
                                    let client_value = client_value.clone();
                                    move |m| {
                                        let cid = client_value.trim().to_string();
                                        if cid.is_empty() {
                                            m.login_status =
                                                "Set your Refract OAuth client id first.".into();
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
                                                "Device sign-in already starting…".into();
                                            return;
                                        }
                                        let (tx, rx) = std::sync::mpsc::channel();
                                        m.device_rx = Some(rx);
                                        m.login_status = "Requesting device code…".into();
                                        std::thread::spawn(move || {
                                            let rt = tokio::runtime::Runtime::new().unwrap();
                                            let _ = tx.send(rt.block_on(device_start(&cid)));
                                        });
                                    }
                                },
                            ))
                            .child(action_button(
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
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0xa6adc8))
                            .child(login_status),
                    )
                    .children(device_info.map(|info| {
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().text_sm().child(info))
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
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .rounded_xl()
                    .bg(rgb(0x181825))
                    .border_1()
                    .border_color(rgb(0x313244))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Tracking & Cache"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .text_sm()
                                    .child(format!("Discord refresh interval: {} days", days)),
                            )
                            .child(action_button(
                                cx,
                                self.model.clone(),
                                "days-inc",
                                "+",
                                |m| {
                                    m.config.discord_refresh_days =
                                        m.config.discord_refresh_days.saturating_add(1);
                                    m.config.save().ok();
                                },
                            ))
                            .child(action_button(
                                cx,
                                self.model.clone(),
                                "days-dec",
                                "-",
                                |m| {
                                    if m.config.discord_refresh_days > 1 {
                                        m.config.discord_refresh_days -= 1;
                                        m.config.save().ok();
                                    }
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .text_sm()
                                    .child(format!("Process poll interval: {}s", poll_secs)),
                            )
                            .child(action_button(
                                cx,
                                self.model.clone(),
                                "poll-inc",
                                "+",
                                |m| {
                                    m.config.poll_interval_secs =
                                        m.config.poll_interval_secs.saturating_add(1);
                                    m.config.save().ok();
                                },
                            ))
                            .child(action_button(
                                cx,
                                self.model.clone(),
                                "poll-dec",
                                "-",
                                |m| {
                                    if m.config.poll_interval_secs > 1 {
                                        m.config.poll_interval_secs -= 1;
                                        m.config.save().ok();
                                    }
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(div().text_sm().text_color(rgb(0xa6adc8)).child(format!(
                                "Cache: {} games (last refresh: {})",
                                cache_count, last_refresh
                            )))
                            .child(action_button(
                                cx,
                                self.model.clone(),
                                "refresh-cache",
                                "Refresh now",
                                |m| {
                                    if m.refresh_rx.is_some() {
                                        m.status_msg = "Cache refresh already running…".into();
                                        return;
                                    }
                                    let (tx, rx) = std::sync::mpsc::channel();
                                    m.refresh_rx = Some(rx);
                                    m.status_msg = "Refreshing Discord cache…".into();
                                    std::thread::spawn(move || {
                                        let rt = tokio::runtime::Runtime::new().unwrap();
                                        let _ = tx.send(rt.block_on(fetch_games()));
                                    });
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .rounded_xl()
                    .bg(rgb(0x181825))
                    .border_1()
                    .border_color(rgb(0x313244))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Data & Rules"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(action_button(
                                cx,
                                self.model.clone(),
                                "export",
                                "Export sessions CSV",
                                |m| {
                                    let dest =
                                        crate::config::data_dir().join("sessions_export.csv");
                                    let path_str = dest.to_string_lossy().to_string();
                                    let res = m
                                        .storage
                                        .export_csv(&path_str)
                                        .map(|n| format!("Exported {} rows to {}", n, path_str))
                                        .unwrap_or_else(|e| format!("Export failed: {}", e));
                                    m.export_status = res;
                                },
                            ))
                            .child(action_button(
                                cx,
                                self.model.clone(),
                                "add-game-settings",
                                "+ Add game folder",
                                |m| {
                                    start_add_game_flow(m);
                                },
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0xa6adc8))
                            .child(export_status),
                    )
                    .children(rules.iter().map(|r| {
                        let label = format!("{} — {}", r.game_name, r.folder);
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .py_1()
                            .child(div().text_sm().child(label))
                            .child(action_button(
                                cx,
                                self.model.clone(),
                                SharedString::from(format!("remove-rule-{}", r.id)),
                                "Remove",
                                {
                                    let id = r.id;
                                    move |m| {
                                        m.storage.remove_rule(id).ok();
                                        m.reload_rules();
                                        m.reload_summaries();
                                    }
                                },
                            ))
                    })),
            )
            .into_any_element()
    }

    fn render_add_game(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (add_folder, add_status, library_games) = {
            let m = self.model.read(cx);
            (
                m.add_folder.clone(),
                m.add_status.clone(),
                m.library_games.clone(),
            )
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, g) in library_games.iter().enumerate() {
            let title = match g.year {
                Some(y) => format!("{} ({})", g.title, y),
                None => g.title.clone(),
            };
            let folder = add_folder.clone();
            let rid = g.refract_id.clone();
            let gname = g.title.clone();
            rows.push(
                div()
                    .id(SharedString::from(format!("pick-game-{}", i)))
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(0x181825))
                    .border_1()
                    .border_color(rgb(0x313244))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0x2a2b3c)))
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.model.update(cx, |m, cx| {
                            if let Err(e) = m.storage.add_rule(&folder, &gname, Some(&rid)) {
                                m.add_status = format!("Failed to save rule: {}", e);
                                cx.notify();
                                return;
                            }
                            m.reload_rules();
                            m.reload_summaries();
                            m.status_msg = format!("Added game rule: {} → {}", gname, folder);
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
            .gap_3()
            .p_5()
            .flex_1()
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .child("Add game"),
            )
            .child(div().text_sm().child(format!("Folder: {}", add_folder)))
            .child(div().text_sm().text_color(rgb(0xa6adc8)).child(add_status))
            .child(
                div()
                    .id("library-list")
                    .flex()
                    .flex_col()
                    .gap_2()
                    .overflow_y_scroll()
                    .flex_1()
                    .children(rows),
            )
            .child(
                div()
                    .id("back-home")
                    .px_4()
                    .py_2()
                    .rounded_lg()
                    .bg(rgb(0x313244))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0x45475a)))
                    .child("Back to Home")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.update(cx, |m, cx| {
                            m.view = ViewMode::Home;
                            cx.notify();
                        });
                    })),
            )
            .into_any_element()
    }
}

fn start_add_game_flow(m: &mut AppModel) {
    if !m.has_auth {
        m.add_status = "Sign in to Refract (or save an API key) in Settings first.".into();
        m.add_folder.clear();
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
    m.add_status = "Choose the game folder in the dialog…".into();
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

fn game_icon_element(path: Option<PathBuf>, name: &str, size: f32) -> AnyElement {
    if let Some(p) = path {
        return img(p)
            .size(px(size))
            .rounded_md()
            .with_fallback({
                let n = name.to_string();
                move || monogram_badge(&n, size)
            })
            .into_any_element();
    }
    monogram_badge(name, size)
}

fn monogram_badge(name: &str, size: f32) -> AnyElement {
    let initial = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string());
    div()
        .size(px(size))
        .rounded_md()
        .bg(rgb(0x313244))
        .flex()
        .items_center()
        .justify_center()
        .text_color(rgb(0x89b4fa))
        .font_weight(FontWeight::BOLD)
        .text_sm()
        .child(initial)
        .into_any_element()
}

fn tab_button(
    cx: &mut Context<GintokiView>,
    model: Entity<AppModel>,
    id: &'static str,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&mut AppModel) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px_4()
        .py_2()
        .rounded_lg()
        .bg(if active { rgb(0x313244) } else { rgb(0x181825) })
        .text_color(if active { rgb(0x89b4fa) } else { rgb(0xa6adc8) })
        .font_weight(if active {
            FontWeight::BOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_sm()
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0x2a2b3c)))
        .child(label)
        .on_click(cx.listener(move |_, _, _, cx| {
            model.update(cx, |m, cx| {
                on_click(m);
                cx.notify();
            });
        }))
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
        .px_3()
        .py_2()
        .rounded_lg()
        .bg(rgb(0x313244))
        .hover(|s| s.bg(rgb(0x45475a)))
        .cursor_pointer()
        .text_color(rgb(0xcdd6f4))
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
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

    // Background sync worker
    let auth_store = AuthStore::load();
    let worker_auth = RefractAuth::new(auth_store);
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
            let (success, message) = match res {
                Ok(msg) => (true, msg),
                Err(e) => (false, e.to_string()),
            };
            let _ = sync_result_tx.send(SyncResult {
                session_id: req.session_id,
                target: "refract".to_string(),
                success,
                message,
            });
        }
    });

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

            let model = cx.new(|_| AppModel::new(sync_tx, sync_rx));
            let model_for_view = model.clone();
            let bounds = Bounds::centered(None, size(px(720.0), px(580.0)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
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
                                    m.status_msg = format!("Refract: {}", res.message);
                                } else {
                                    m.status_msg = format!("Refract sync error: {}", res.message);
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
                                                    "Which Refract game is in {}? ({} in library)",
                                                    m.add_folder,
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
                                                m.status_msg = format!(
                                                    "Cache refreshed: {} games",
                                                    m.cache.games.len()
                                                );
                                            }
                                            Err(e) => {
                                                m.status_msg = format!("Refresh failed: {}", e)
                                            }
                                        }
                                        changed = true;
                                    }
                                    Ok(Err(e)) => {
                                        m.refresh_rx = None;
                                        m.status_msg = format!("Refresh failed: {}", e);
                                        changed = true;
                                    }
                                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                        m.refresh_rx = None;
                                        m.status_msg = "Refresh failed.".into();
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
                                        m.login_status = format!("Browser sign in failed: {}", e);
                                        changed = true;
                                    }
                                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                        m.pkce_rx = None;
                                        m.login_status =
                                            "Browser sign in failed (worker stopped)".into();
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
                                                format!("Device sign in failed: {}", e);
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
                                                "{} → {} [{}]",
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

                                let current_key = m.active.as_ref().map(|a| a.game_key.clone());
                                let current_paused = m.active.as_ref().is_some_and(|a| a.paused);
                                match (matched, current_key) {
                                    (Some(info), Some(key)) if info.id == key => {
                                        // Same game running; if it was paused because process exited, resume
                                        if current_paused {
                                            if let Some(ref mut act) = m.active {
                                                act.paused = false;
                                                act.last_tick = Instant::now();
                                                m.status_msg =
                                                    format!("Resumed tracking {}", act.name);
                                            }
                                        }
                                    }
                                    (Some(info), Some(_)) => {
                                        // Different game
                                        m.finalize_active(true);
                                        m.start_active(info);
                                    }
                                    (Some(info), None) => {
                                        m.start_active(info);
                                    }
                                    (None, Some(_)) => {
                                        // Game exited
                                        m.finalize_active(true);
                                        m.status_msg = "Game closed. Session saved.".into();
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
