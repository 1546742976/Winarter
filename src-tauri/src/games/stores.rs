//! Bounded Windows game discovery. A store record is a hint for where to
//! look, never a command to run. Keep regional editions separate by path.
use super::{
    game_title,
    library::{game_binary, local, read, Library},
    provider,
};
use crate::rules::basename;
use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use winreg::{enums::*, RegKey};

pub(super) fn is_helper(lower: &str) -> bool {
    [
        "unins",
        "install",
        "安装",
        "卸载",
        "setup",
        "launcher",
        "patcher",
        "update",
        "helper",
        "reporter",
        "anticheat",
        "anti-cheat",
        "cheat",
        "battleye",
        "redist",
        "crash",
        "bootstrap",
        "service",
        "repair",
        "webview",
        "dedicatedserver",
        "vconsole",
        "ace-",
        "_be.exe",
        "_eac",
        "dxsetup",
    ]
    .iter()
    .any(|s| lower.contains(s))
        || matches!(
            lower,
            "wegame.exe"
                | "riotclientservices.exe"
                | "steam.exe"
                | "epicgameslauncher.exe"
                | "battle.net.exe"
                | "eadesktop.exe"
                | "ubisoftconnect.exe"
                | "galaxyclient.exe"
                | "leagueclient.exe"
                | "explorer.exe"
                | "winarter.exe"
                | "winarterguard.exe"
                | "winarter-mcp.exe"
        )
        || provider(lower).is_some()
}

fn fixed(drive: u8) -> bool {
    if !drive.is_ascii_alphabetic() {
        return false;
    }
    let path = [u16::from(drive), 58, 92, 0];
    // SAFETY: a drive letter followed by :\ and a terminating NUL.
    unsafe { GetDriveTypeW(path.as_ptr()) == 3 } // DRIVE_FIXED
}

pub(super) fn local_folder(path: &Path) -> bool {
    let Some(s) = path.to_str() else { return false };
    if !path.is_absolute() || s.as_bytes().get(1) != Some(&b':') || !fixed(s.as_bytes()[0]) {
        return false;
    }
    let mut current = PathBuf::new();
    for part in path.components() {
        current.push(part);
        match part {
            Component::Prefix(_) | Component::RootDir => (),
            Component::Normal(_) if local(&current) => (),
            _ => return false,
        }
    }
    current.file_name().is_some()
}

// Read just the executable component. Avoid treating a flag, an MSI product
// command, a traversal or a network share as the installation directory.
fn uninstall_folder(s: &str) -> Option<&Path> {
    let s = s.trim();
    let file = if let Some(quoted) = s.strip_prefix('"') {
        quoted.split_once('"')?.0
    } else {
        let n = s.to_ascii_lowercase().find(".exe")? + 4;
        if !s[n..].is_empty() && !s[n..].starts_with(char::is_whitespace) {
            return None;
        }
        &s[..n]
    };
    let exe = basename(file).to_lowercase();
    if !exe.ends_with(".exe") || !["unins", "卸载", "remove"].iter().any(|w| exe.contains(w)) {
        return None;
    }
    Path::new(file).parent()
}

fn store(path: &Path) -> Option<&'static str> {
    for part in path.ancestors().filter_map(Path::file_name) {
        let name = part.to_string_lossy().to_lowercase();
        match name.as_str() {
            "wegameapps" | "rail_apps" | "tencent games" | "腾讯游戏" => return Some("WeGame"),
            "riot games" => return Some("Riot"),
            "gog games" | "gog galaxy" => return Some("GOG"),
            "ea games" | "origin games" | "electronic arts" => return Some("EA"),
            "xboxgames" => return Some("Xbox"),
            "ubisoft" | "ubisoft game launcher" | "ubisoft games" => return Some("Ubisoft"),
            "hoyoplay" | "mihoyo launcher" | "米哈游启动器" | "mihoyo" => {
                return Some("米哈游")
            }
            "battle.net" | "blizzard" | "blizzard entertainment" | "战网" => return Some("战网"),
            "netease" | "netease games" | "网易游戏" => return Some("网易"),
            _ => {}
        }
    }
    None
}

fn known_title(name: &str) -> bool {
    let title = name.to_lowercase();
    [
        "无畏契约",
        "英雄联盟",
        "valorant",
        "league of legends",
        "穿越火线",
        "地下城与勇士",
        "三角洲行动",
        "战舰世界",
        "坦克世界",
        "永劫无间",
        "原神",
        "星穹铁道",
        "绝区零",
        "鸣潮",
        "崩坏",
        "genshin impact",
        "diablo",
        "暗黑破坏神",
        "魔兽世界",
        "战地",
        "world of warcraft",
        "守望先锋",
        "overwatch",
        "hearthstone",
        "炉石传说",
        "starcraft",
        "星际争霸",
        "使命召唤",
        "call of duty",
        "魔兽争霸",
        "warcraft",
        "wuthering waves",
        "最终幻想",
        "fortnite",
        "rainbow six",
        "roblox",
        "逃离塔科夫",
        "minecraft",
    ]
    .iter()
    .any(|s| title.contains(s))
}

// Shipping executables outside a launcher must have an actual engine layout.
pub(super) fn shipping_title(app: &str) -> Option<String> {
    let p = Path::new(app);
    let exe = basename(app);
    let lower = exe.to_ascii_lowercase();
    let title = lower.strip_suffix("-win64-shipping.exe")?;
    if title.is_empty()
        || is_helper(&lower)
        || !p
            .parent()?
            .to_string_lossy()
            .to_ascii_lowercase()
            .replace('/', r"\")
            .ends_with(r"\binaries\win64")
    {
        return None;
    }
    let project = p.ancestors().nth(3)?.file_name()?.to_str()?;
    if project.eq_ignore_ascii_case("engine") {
        return None;
    }
    Some(if matches!(title, "game" | "client") {
        project.to_string()
    } else {
        exe[..title.len()].to_owned()
    })
}

#[derive(Default)]
pub(super) struct Stores {
    roots: BTreeMap<String, (PathBuf, String, &'static str)>,
}
impl Stores {
    fn add(&mut self, path: &Path, label: &str, source: &'static str) {
        let path = PathBuf::from(path.to_string_lossy().replace('/', r"\"));
        if self.roots.len() >= 1536
            || !path.is_absolute()
            || path.to_string_lossy().as_bytes().get(1) != Some(&b':')
            || path.components().any(|c| c == Component::ParentDir)
            || path.file_name().is_none()
            || (path.components().count() == 3
                && matches!(
                    basename(&path.to_string_lossy())
                        .to_ascii_lowercase()
                        .as_str(),
                    "windows" | "users" | "program files" | "program files (x86)" | "programdata"
                ))
            || label.is_empty()
            || label.len() > 240
            || label.chars().any(char::is_control)
        {
            return;
        }
        self.roots
            .entry(path.to_string_lossy().trim_end_matches('\\').to_lowercase())
            .or_insert((path, label.into(), source));
    }

    pub(super) fn registered(
        &mut self,
        name: &str,
        location: Option<&str>,
        uninstall: Option<&str>,
    ) {
        let Some(path) = location
            .filter(|s| !s.trim().is_empty())
            .map(Path::new)
            .or_else(|| uninstall.and_then(uninstall_folder))
        else {
            return;
        };
        let lower = path.to_string_lossy().to_lowercase();
        if lower.contains("steamapps") || lower.contains("epic games") {
            return;
        }
        let source = store(path);
        if source.is_some() || known_title(name) {
            self.add(path, name, source.unwrap_or("已安装"));
        }
    }

    fn children(&mut self, folder: &Path, source: &'static str) {
        if !local_folder(folder) {
            return;
        }
        let Ok(entries) = fs::read_dir(folder) else {
            return;
        };
        for entry in entries.flatten().take(256) {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let lower = name.to_lowercase();
            if matches!(
                lower.as_str(),
                "common_apps"
                    | "rail_apps"
                    | "rail_user_data"
                    | "downloading"
                    | "riot client"
                    | "riot vanguard"
                    | "redist"
                    | "dependencies"
                    | "temp"
                    | "cache"
                    | "support"
                    | "launcher"
                    | "engine"
                    | "gamebar"
                    | "shared"
                    | "easyanticheat"
            ) || lower.starts_with("dependency_shared")
                || lower.contains("launcher")
                || lower.contains("加速器")
            {
                continue;
            }
            let mut title = name.as_str();
            if let Some((base, tail)) = name.rsplit_once('(') {
                if tail
                    .strip_suffix(')')
                    .is_some_and(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()))
                {
                    title = base.trim();
                }
            }
            self.add(&entry.path(), title, source);
        }
    }

    fn root(&mut self, root: &Path) {
        for (dir, source) in [
            ("WeGameApps", "WeGame"),
            ("WeGameApps/rail_apps", "WeGame"),
            ("WeGameApps/common_apps", "WeGame"),
            ("WeGame/WeGameApps/rail_apps", "WeGame"),
            ("Riot Games", "Riot"),
            ("腾讯游戏", "WeGame"),
            ("XboxGames", "Xbox"),
            ("GOG Games", "GOG"),
            ("EA Games", "EA"),
            ("Origin Games", "EA"),
            ("Ubisoft/Ubisoft Game Launcher/games", "Ubisoft"),
            ("HoYoPlay/games", "米哈游"),
            ("miHoYo Launcher/games", "米哈游"),
            ("网易游戏", "网易"),
            ("NetEase Games", "网易"),
            ("Games", "本地游戏"),
            ("游戏", "本地游戏"),
        ] {
            self.children(&root.join(dir), source);
        }
    }

    fn riot(&mut self, root: &Path) {
        if !local_folder(root) {
            return;
        }
        let dir = root.join("Metadata");
        if local_folder(&dir) {
            if let Ok(entries) = fs::read_dir(&dir) {
                for d in entries.flatten().take(64) {
                    if !d.file_type().is_ok_and(|t| t.is_dir()) || !local(&d.path()) {
                        continue;
                    }
                    let Ok(files) = fs::read_dir(d.path()) else {
                        continue;
                    };
                    for f in files.flatten().take(32) {
                        if !f
                            .file_name()
                            .to_string_lossy()
                            .ends_with(".product_settings.yaml")
                        {
                            continue;
                        }
                        let Some(raw) = read(&f.path()) else { continue };
                        if let Some(path) = raw.lines().find_map(|s| {
                            s.trim_start_matches('\u{feff}')
                                .strip_prefix("product_install_full_path:")
                        }) {
                            let value = path.trim().trim_matches(['"', '\'']);
                            self.add(Path::new(value), &d.file_name().to_string_lossy(), "Riot");
                        }
                    }
                }
            }
        }
        if let Some(raw) = read(&root.join("RiotClientInstalls.json")) {
            if let Ok(value) =
                serde_json::from_str::<serde_json::Value>(raw.trim_start_matches('\u{feff}'))
            {
                if let Some(paths) = value["associated_client"].as_object() {
                    for p in paths.keys().take(96) {
                        let path = Path::new(p);
                        if path.to_string_lossy().contains("..") {
                            continue;
                        }
                        self.add(path, basename(p.trim_end_matches(['\\', '/'])), "Riot");
                    }
                }
            }
        }
    }

    fn registry(&mut self) {
        for (key, field, source) in [
            (r"Software\GOG.com\Games", "path", "GOG"),
            (
                r"Software\Ubisoft\Launcher\Installs",
                "InstallDir",
                "Ubisoft",
            ),
            (r"Software\EA Games", "Install Dir", "EA"),
        ] {
            for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
                let Ok(games) =
                    RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(key, KEY_READ | view)
                else {
                    continue;
                };
                for id in games.enum_keys().flatten().take(512) {
                    if let Ok(path) = games
                        .open_subkey_with_flags(&id, KEY_READ | view)
                        .and_then(|k| k.get_value::<String, _>(field))
                    {
                        self.add(
                            Path::new(&path),
                            basename(path.trim_end_matches(['\\', '/'])),
                            source,
                        );
                    }
                }
            }
        }
    }

    fn collect(self, lib: &mut Library) {
        for (_, (root, title, source)) in self.roots {
            if !local_folder(&root) {
                continue;
            }
            let folder = root
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            let Some(path) = game_binary(&root, &title, folder) else {
                continue;
            };
            if !path.parent().is_some_and(local_folder) {
                continue;
            }
            let exe = path.to_string_lossy();
            let known = game_title(&exe);
            // Conventional directory names alone are weaker evidence than a
            // store manifest. Avoid listing launchers and non-game utilities.
            if known.is_none()
                && matches!(source, "本地游戏" | "已安装" | "网易" | "Riot")
                && shipping_title(&exe).is_none()
                && !unity_game(&path)
            {
                continue;
            }
            let name = known.unwrap_or(&title);
            lib.add_game(&path, name, source);
        }
    }
    pub(super) fn scan(mut self, lib: &mut Library) {
        if let Some(data) = std::env::var_os("ProgramData") {
            self.riot(&PathBuf::from(data).join("Riot Games"));
        }
        self.registry();
        // SAFETY: this Win32 query has no arguments and returns a drive mask.
        let mask = unsafe { GetLogicalDrives() };
        for i in 0..26 {
            if mask & (1 << i) != 0 && fixed(b'A' + i) {
                self.root(Path::new(&format!("{}:\\", char::from(b'A' + i))));
            }
        }
        for key in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(dir) = std::env::var_os(key) {
                self.root(&PathBuf::from(dir));
            }
        }
        self.collect(lib);
    }
}

pub(super) fn unity_game(exe: &Path) -> bool {
    let Some(dir) = exe.parent() else {
        return false;
    };
    let Some(name) = exe.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let data = dir.join(format!("{name}_Data"));
    local(&data) && local(&dir.join("UnityPlayer.dll")) && local(&data.join("globalgamemanagers"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(dir: &Path, file: &str, text: &str) -> PathBuf {
        let path = dir.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn separate_regional_installs_after_matching_riot_metadata_and_wegame_uninstall_records() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let exe = "ShooterGame/Binaries/Win64/VALORANT-Win64-Shipping.exe";
        let riot = root.join("International/Riot Games/VALORANT/live");
        let cn = root.join("WeGameApps/rail_apps/无畏契约(2001715)/live");
        put(&riot, exe, "");
        put(&cn, exe, "");
        put(&cn, "VALORANT.exe", "");
        put(root, "自定路径/英雄联盟/Game/League of Legends.exe", "");
        put(root, "自定路径/英雄联盟/LeagueClient.exe", "");
        let uninstall = put(root, "自定路径/英雄联盟/英雄联盟卸载.exe", "");
        let data = root.join("Data/Riot Games");
        let forward = riot.to_string_lossy().replace('\\', "/");
        put(
            &data,
            "Metadata/valorant.live/valorant.live.product_settings.yaml",
            &format!("\u{feff}product_install_full_path: \"{forward}\"\n"),
        );
        put(
            &data,
            "RiotClientInstalls.json",
            &serde_json::json!({"associated_client":{format!("{forward}/"):"ignored.exe"}})
                .to_string(),
        );
        let mut catalog = Stores::default();
        catalog.riot(&data);
        assert_eq!(catalog.roots.len(), 1);
        catalog.registered(
            "英雄联盟",
            Some(""),
            Some(&format!("\"{}\" -uninstall", uninstall.display())),
        );
        catalog.root(root);
        let mut lib = Library::default();
        catalog.collect(&mut lib);
        assert_eq!(lib.games.len(), 3);
        let editions: Vec<_> = lib.games.iter().filter(|g| g.name == "无畏契约").collect();
        assert_eq!(editions.len(), 2);
        assert!(editions
            .iter()
            .any(|g| g.source == "WeGame" && Path::new(&g.app).starts_with(&cn)));
        assert!(editions
            .iter()
            .any(|g| g.source == "Riot" && Path::new(&g.app).starts_with(&riot)));
        assert!(lib.by_name()["valorant-win64-shipping.exe"].is_none());
        assert_eq!(
            lib.by_name()["league of legends.exe"].unwrap().name,
            "英雄联盟"
        );
    }

    #[test]
    fn other_stores_and_local_engine_layouts_ignore_launchers_and_tools() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let paths = [
            ("XboxGames/Foobar/Content/Foobar.exe", "Xbox"),
            ("GOG Games/Novel/Novel.exe", "GOG"),
            ("EA Games/FC/fc26.exe", "EA"),
            (
                "Ubisoft/Ubisoft Game Launcher/games/Siege/RainbowSix.exe",
                "Ubisoft",
            ),
            ("HoYoPlay/games/原神/YuanShen.exe", "米哈游"),
            ("网易游戏/永劫无间/NarakaBladepoint.exe", "网易"),
            (
                "Games/Adventure/Client/Binaries/Win64/Quest-Win64-Shipping.exe",
                "本地游戏",
            ),
            ("游戏/独立游戏/Example.exe", "本地游戏"),
            ("战网/WoW/_retail_/Wow.exe", "战网"),
        ];
        for (game, _) in paths {
            put(root, game, "");
        }
        for name in [
            "游戏/独立游戏/Example_Data/globalgamemanagers",
            "游戏/独立游戏/UnityPlayer.dll",
            "Games/Utility/Utility.exe",
            "Games/Utility/Launcher.exe",
            "XboxGames/AntiCheat/AntiCheat.exe",
            "GOG Games/Setup/Setup.exe",
            "EA Games/Installer/Installer.exe",
            "Riot Games/Riot Client/RiotClientServices.exe",
            "WeGameApps/rail_apps/启动器/Launcher.exe",
            "Games/Old/Engine/Binaries/Win64/Tool-Win64-Shipping.exe",
        ] {
            put(root, name, "");
        }
        let mut catalog = Stores::default();
        catalog.root(root);
        catalog.registered("魔兽世界", root.join("战网/WoW").to_str(), None);
        let mut lib = Library::default();
        catalog.collect(&mut lib);
        assert_eq!(
            lib.games.len(),
            paths.len(),
            "{:?}",
            lib.games.iter().map(|g| &g.app).collect::<Vec<_>>()
        );
        for (name, source) in paths {
            let game = lib.by_name()[&basename(name).to_lowercase()].unwrap();
            assert_eq!(game.source, source);
        }
    }

    #[test]
    fn reject_network_parent_and_ambiguous_launch_hints() {
        let mut catalog = Stores::default();
        for path in [
            r"\\host\share\Game",
            r"D:\Games\..\Tools",
            r".\example",
            r"C:\",
            r"C:\Windows",
        ] {
            catalog.registered("魔兽世界", Some(path), None);
        }
        assert!(catalog.roots.is_empty());
        for command in [
            r"msiexec /x id",
            r"C:\Games\Login.exe --uninstall",
            r"C:\Games\Uninstall.exe.bak",
        ] {
            assert!(uninstall_folder(command).is_none());
        }
        assert_eq!(
            uninstall_folder(r"D:\WeGameApps\My Game\Uninstall.exe /S"),
            Some(Path::new(r"D:\WeGameApps\My Game"))
        );
        assert_eq!(
            shipping_title(r"C:\Games\RPG\Binaries\Win64\Client-Win64-Shipping.exe").as_deref(),
            Some("RPG")
        );
        for file in [
            r"C:\Tools\RPG-Win64-Shipping.exe",
            r"C:\Games\Engine\Binaries\Win64\RPG-Win64-Shipping.exe",
            r"C:\Games\RPG\Binaries\Win64\CrashReporter-Win64-Shipping.exe",
        ] {
            assert!(shipping_title(file).is_none());
        }
    }
}
