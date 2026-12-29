use crate::config::Config;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscordGame {
    pub id: String,
    pub name: String,
    pub steam_ids: Vec<String>,
    /// Non-launcher executable relative paths for the current OS (e.g. "disco elysium/disco.exe").
    pub executables: Vec<String>,
    /// Launcher executable relative paths for the current OS.
    #[serde(default)]
    pub launchers: Vec<String>,
    /// Discord CDN icon hash (`https://cdn.discordapp.com/app-icons/{id}/{icon_hash}.png`).
    #[serde(default)]
    pub icon_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheFile {
    #[serde(default)]
    format: u32,
    fetched_at: i64,
    games: Vec<DiscordGame>,
}

const CACHE_FORMAT: u32 = 3;

struct ExeEntry {
    game: usize,
    /// Lowercased, backslash-normalized relative path (either "dir/exe.exe" or "exe.exe").
    rel: String,
    launcher: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchVia {
    /// Full relative path from Discord matched the process path.
    DiscordPath,
    /// A bare filename entry from Discord matched the process filename.
    DiscordName,
    /// The process folder matches a Discord entry's folder and the exe name overlaps the game.
    DiscordFolder,
}

pub enum ProcessMatch<'a> {
    Found { game: &'a DiscordGame, ambiguous: bool, via: MatchVia },
    /// The only matching entries carry a folder and no process path was available to check it.
    SkippedNoPath,
    None,
}

pub struct DiscordCache {
    pub games: Vec<DiscordGame>,
    entries: Vec<ExeEntry>,
    by_basename: HashMap<String, Vec<usize>>,
    /// Last folder segment of folder-carrying entries -> entry indices.
    by_folder_tail: HashMap<String, Vec<usize>>,
    fetched_at: Option<i64>,
    format: u32,
}

/// Executables that share their name with many unrelated apps and must never match by
/// folder/name heuristics alone.
const GENERIC_HOSTS: &[&str] = &[
    "java.exe",
    "javaw.exe",
    "python.exe",
    "pythonw.exe",
    "node.exe",
    "electron.exe",
    "dotnet.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "wscript.exe",
    "cscript.exe",
    "conhost.exe",
    "svchost.exe",
    "rundll32.exe",
    "msiexec.exe",
    "explorer.exe",
    "launcher.exe",
    "dxsetup.exe",
    "unins000.exe",
    "setup.exe",
];

fn stem(s: &str) -> &str {
    s.rsplit(['/', '\\']).next().unwrap_or(s).rsplit_once('.').map(|(a, _)| a).unwrap_or(s)
}

fn is_generic_host(exe_name: &str) -> bool {
    GENERIC_HOSTS.iter().any(|g| g.eq_ignore_ascii_case(exe_name))
}

/// Whether the process executable name plausibly names the game: overlap with Discord's
/// executable name or with a significant word of the game title.
fn name_overlaps(proc_stem: &str, entry_stem: &str, game_name: &str) -> bool {
    if proc_stem.len() < 3 {
        return false;
    }
    if entry_stem.len() >= 3 && (proc_stem.contains(entry_stem) || entry_stem.contains(proc_stem)) {
        return true;
    }
    let g = game_name.to_lowercase();
    if g.contains(proc_stem) || proc_stem.contains(&g) {
        return true;
    }
    g.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 4)
        .any(|w| proc_stem.contains(w))
}

fn current_os() -> &'static str {
    if cfg!(target_os = "windows") {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

fn basename(entry: &str) -> String {
    entry
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(entry)
        .to_lowercase()
}

fn normalize_path(p: &str) -> String {
    p.replace('/', "\\").to_lowercase()
}

pub fn normalize_title(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

impl DiscordCache {
    pub fn new() -> Self {
        Self {
            games: Vec::new(),
            entries: Vec::new(),
            by_basename: HashMap::new(),
            by_folder_tail: HashMap::new(),
            fetched_at: None,
            format: CACHE_FORMAT,
        }
    }

    pub fn path() -> PathBuf {
        let base = directories::ProjectDirs::from("com", "gintoki", "gintoki")
            .map(|d| d.data_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("discord_cache.json")
    }

    pub fn load() -> Self {
        let p = Self::path();
        if let Ok(s) = std::fs::read_to_string(&p) {
            if let Ok(cf) = serde_json::from_str::<CacheFile>(&s) {
                let mut c = Self {
                    games: cf.games,
                    entries: Vec::new(),
                    by_basename: HashMap::new(),
                    by_folder_tail: HashMap::new(),
                    fetched_at: Some(cf.fetched_at),
                    format: cf.format,
                };
                c.rebuild_index();
                return c;
            }
        }
        Self::new()
    }

    fn rebuild_index(&mut self) {
        self.entries.clear();
        self.by_basename.clear();
        self.by_folder_tail.clear();
        for (i, g) in self.games.iter().enumerate() {
            for (list, launcher) in [(&g.executables, false), (&g.launchers, true)] {
                for exe in list {
                    let rel = normalize_path(exe);
                    let key = basename(&rel);
                    let ei = self.entries.len();
                    self.entries.push(ExeEntry { game: i, rel, launcher });
                    self.by_basename.entry(key).or_default().push(ei);
                    if let Some((folder, _)) = self.entries[ei].rel.rsplit_once('\\') {
                        let tail = folder.rsplit('\\').next().unwrap_or(folder).to_string();
                        self.by_folder_tail.entry(tail).or_default().push(ei);
                    }
                }
            }
        }
    }

    pub fn should_refresh(&self, cfg: &Config) -> bool {
        if self.format != CACHE_FORMAT {
            return true;
        }
        let now = now_unix();
        match (self.fetched_at, cfg.last_discord_refresh.as_deref()) {
            (Some(t), _) => {
                let days = cfg.discord_refresh_days.max(1) as i64;
                now - t > days * 86400
            }
            _ => true,
        }
    }

    pub async fn refresh(&mut self, cfg: &mut Config) -> anyhow::Result<()> {
        let games = fetch_games().await?;
        self.apply_fetched(games, cfg)
    }

    /// Stores a freshly downloaded detectable list and persists cache + config.
    pub fn apply_fetched(&mut self, games: Vec<DiscordGame>, cfg: &mut Config) -> anyhow::Result<()> {
        let now = now_unix();
        self.games = games;
        self.fetched_at = Some(now);
        self.format = CACHE_FORMAT;
        self.rebuild_index();
        cfg.last_discord_refresh = Some(chrono::Utc::now().to_rfc3339());
        cfg.save().ok();

        let cf = CacheFile { format: CACHE_FORMAT, fetched_at: now, games: self.games.clone() };
        let p = Self::path();
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        std::fs::write(&p, serde_json::to_string(&cf)?)?;
        Ok(())
    }

    /// Resolve the first hit in `ids` to a game, flagging when several distinct games claim it.
    fn resolve(&self, ids: &[usize]) -> Option<(&DiscordGame, bool)> {
        let first = *ids.first()?;
        let first_id = &self.games[first].id;
        let ambiguous = ids.iter().any(|&i| &self.games[i].id != first_id);
        Some((&self.games[first], ambiguous))
    }

    /// Look up a running process. `exe_name` is the process image name (e.g. "disco.exe"),
    /// `exe_path` is the full path when available.
    ///
    /// Entries that contain a folder (e.g. "illarion/jre/bin/java.exe") only match a process
    /// whose full path ends with that folder and filename. Bare filenames match on filename,
    /// preferring non-launcher entries; if several distinct games claim the name, it is
    /// reported as ambiguous.
    pub fn lookup_process(&self, exe_name: &str, exe_path: Option<&str>) -> ProcessMatch<'_> {
        let key = exe_name.rsplit(['/', '\\']).next().unwrap_or(exe_name).to_lowercase();
        let path_norm = exe_path.map(normalize_path);

        let mut folder_hits: Vec<usize> = Vec::new();
        let mut bare_nonlauncher: Vec<usize> = Vec::new();
        let mut bare_launcher: Vec<usize> = Vec::new();
        let mut has_folder_candidates = false;

        if let Some(indices) = self.by_basename.get(&key) {
            for &ei in indices {
                let e = &self.entries[ei];
                if e.rel.contains('\\') {
                    has_folder_candidates = true;
                    if let Some(ref p) = path_norm {
                        if p.len() > e.rel.len()
                            && p.ends_with(&e.rel)
                            && p.as_bytes()[p.len() - e.rel.len() - 1] == b'\\'
                        {
                            folder_hits.push(e.game);
                        }
                    }
                } else if e.launcher {
                    bare_launcher.push(e.game);
                } else {
                    bare_nonlauncher.push(e.game);
                }
            }
        }

        if let Some((game, ambiguous)) = self.resolve(&folder_hits) {
            return ProcessMatch::Found { game, ambiguous, via: MatchVia::DiscordPath };
        }
        if let Some((game, ambiguous)) = self.resolve(&bare_nonlauncher) {
            return ProcessMatch::Found { game, ambiguous, via: MatchVia::DiscordName };
        }
        if let Some((game, ambiguous)) = self.resolve(&bare_launcher) {
            return ProcessMatch::Found { game, ambiguous, via: MatchVia::DiscordName };
        }
        if path_norm.is_none() && has_folder_candidates {
            return ProcessMatch::SkippedNoPath;
        }

        // Folder-prefix fallback: e.g. "...\Disco Elysium\Disco Elysium.exe" where Discord lists
        // "disco elysium/disco.exe". Requires the folder AND an overlapping exe name.
        if let Some(ref p) = path_norm {
            if let Some(hit) = self.lookup_folder_fallback(exe_name, p) {
                return hit;
            }
        }
        ProcessMatch::None
    }

    pub fn game_by_id(&self, id: &str) -> Option<&DiscordGame> {
        self.games.iter().find(|g| g.id == id)
    }

    /// Find a Discord entry by normalized title (for manually added rules).
    pub fn game_by_title(&self, title: &str) -> Option<&DiscordGame> {
        let norm = normalize_title(title);
        if norm.is_empty() {
            return None;
        }
        self.games
            .iter()
            .find(|g| normalize_title(&g.name) == norm)
            .or_else(|| {
                self.games.iter().find(|g| {
                    let gn = normalize_title(&g.name);
                    gn.contains(&norm) || norm.contains(&gn)
                })
            })
    }

    /// Steam IDs associated with a game key or title.
    pub fn steam_ids_for(&self, key: &str, name: &str) -> Vec<String> {
        if let Some(g) = self.game_by_id(key) {
            return g.steam_ids.clone();
        }
        if let Some(g) = self.game_by_title(name) {
            return g.steam_ids.clone();
        }
        Vec::new()
    }

    /// Folder + name fallback for builds whose exe filename differs from Discord's entry.
    fn lookup_folder_fallback(&self, exe_name: &str, path_norm: &str) -> Option<ProcessMatch<'_>> {
        let (parent, _file) = path_norm.rsplit_once('\\')?;
        let parent_tail = parent.rsplit('\\').next()?;
        let candidates = self.by_folder_tail.get(parent_tail)?;
        let lower_name = exe_name.to_lowercase();
        let proc_stem = stem(&lower_name).to_string();
        if is_generic_host(exe_name) {
            return None;
        }
        let mut hits: Vec<usize> = Vec::new();
        let mut launcher_hits: Vec<usize> = Vec::new();
        for &ei in candidates {
            let e = &self.entries[ei];
            let Some((entry_folder, entry_exe)) = e.rel.rsplit_once('\\') else {
                continue;
            };
            // The process folder must end with Discord's folder path on a separator boundary.
            if !(parent.len() >= entry_folder.len()
                && parent.ends_with(entry_folder)
                && parent.as_bytes()[parent.len() - entry_folder.len() - 1] == b'\\')
            {
                continue;
            }
            let entry_stem = stem(entry_exe);
            let game = &self.games[e.game];
            if !name_overlaps(&proc_stem, entry_stem, &game.name) {
                continue;
            }
            if e.launcher {
                launcher_hits.push(e.game);
            } else {
                hits.push(e.game);
            }
        }
        if let Some((game, ambiguous)) = self
            .resolve(&hits)
            .or_else(|| self.resolve(&launcher_hits))
        {
            return Some(ProcessMatch::Found {
                game,
                ambiguous,
                via: MatchVia::DiscordFolder,
            });
        }
        None
    }
}

/// Downloads and parses Discord's detectable applications list for the current OS.
pub async fn fetch_games() -> anyhow::Result<Vec<DiscordGame>> {
    let resp = reqwest::Client::new()
        .get("http://discord.com/api/v9/applications/detectable")
        .send()
        .await?
        .json::<serde_json::Value>()
        .await?;

    let os = current_os();
    let arr = resp.as_array().cloned().unwrap_or_default();
    let mut games = Vec::new();
    for item in arr {
        let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let mut steam_ids = Vec::new();
        if let Some(skus) = item.get("third_party_skus").and_then(|v| v.as_array()) {
            for sku in skus {
                if sku.get("distributor").and_then(|v| v.as_str()) == Some("steam") {
                    if let Some(sid) = sku.get("id").and_then(|v| v.as_str()) {
                        steam_ids.push(sid.to_string());
                    }
                }
            }
        }
        let mut executables = Vec::new();
        let mut launchers = Vec::new();
        if let Some(exes) = item.get("executables").and_then(|v| v.as_array()) {
            for e in exes {
                if e.get("os").and_then(|v| v.as_str()) != Some(os) {
                    continue;
                }
                let Some(n) = e.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                let is_launcher = e.get("is_launcher").and_then(|v| v.as_bool()).unwrap_or(false);
                if is_launcher {
                    launchers.push(n.to_string());
                } else {
                    executables.push(n.to_string());
                }
            }
        }
        let icon_hash = item
            .get("icon_hash")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        if !id.is_empty() && !name.is_empty() {
            games.push(DiscordGame {
                id,
                name,
                steam_ids,
                executables,
                launchers,
                icon_hash,
            });
        }
    }
    Ok(games)
}

fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name_of(m: ProcessMatch<'_>) -> Option<&str> {
        match m {
            ProcessMatch::Found { game, .. } => Some(game.name.as_str()),
            _ => None,
        }
    }

    #[test]
    fn folder_fallback_matches_disco_elysium_exe() {
        let cache = DiscordCache::load();
        if cache.games.is_empty() {
            return;
        }
        // Process is "Disco Elysium.exe" in a "Disco Elysium" folder; Discord lists "disco elysium/disco.exe".
        match cache.lookup_process(
            "Disco Elysium.exe",
            Some("D:\\Games\\Disco Elysium\\Disco Elysium.exe"),
        ) {
            ProcessMatch::Found { game, via, ambiguous } => {
                assert_eq!(game.name, "Disco Elysium");
                assert_eq!(via, MatchVia::DiscordFolder);
                assert!(!ambiguous);
            }
            _ => panic!("expected folder fallback match"),
        }
        // Random exe inside a same-named folder without overlapping name does not match.
        assert!(matches!(
            cache.lookup_process("tool.exe", Some("C:\\Disco Elysium\\tool.exe")),
            ProcessMatch::None
        ));
    }

    #[test]
    fn matches_folder_entries_only_with_path() {
        let cache = DiscordCache::load();
        if cache.games.is_empty() {
            return;
        }
        // Disco Elysium: "disco elysium/disco.exe"
        let ok = cache.lookup_process(
            "disco.exe",
            Some("D:\\SteamLibrary\\steamapps\\common\\Disco Elysium\\disco.exe"),
        );
        assert_eq!(name_of(ok), Some("Disco Elysium"));

        // Wrong folder must not match
        let wrong = cache.lookup_process("disco.exe", Some("C:\\Other\\disco.exe"));
        assert!(matches!(wrong, ProcessMatch::None));

        // No path cannot confirm a folder entry
        let nopath = cache.lookup_process("disco.exe", None);
        assert!(matches!(nopath, ProcessMatch::SkippedNoPath));

        // Java must not match Illarion unless run from its folder
        let java_other = cache.lookup_process("java.exe", Some("C:\\Program Files\\Java\\bin\\java.exe"));
        assert!(matches!(java_other, ProcessMatch::None));
        let java_nopath = cache.lookup_process("java.exe", None);
        assert!(matches!(java_nopath, ProcessMatch::SkippedNoPath | ProcessMatch::None));
    }

    #[test]
    fn bare_names_are_ambiguous_across_games() {
        let cache = DiscordCache::load();
        if cache.games.is_empty() {
            return;
        }
        // ">hl2.exe" is a bare filename claimed by Garry's Mod, Team Fortress 2 and Half-Life 2
        match cache.lookup_process(">hl2.exe", None) {
            ProcessMatch::Found { ambiguous, .. } => assert!(ambiguous),
            _ => panic!("expected >hl2.exe to match ambiguously"),
        }
        // "hl2.exe" (bare, with folder variants) belongs only to Garry's Mod
        match cache.lookup_process("hl2.exe", Some("C:\\Games\\GarrysMod\\hl2.exe")) {
            ProcessMatch::Found { game, ambiguous, .. } => {
                assert_eq!(game.name, "Garry's Mod");
                assert!(!ambiguous);
            }
            _ => panic!("expected hl2.exe to match Garry's Mod"),
        }
    }
}