//! Catalog local game libraries without crawling drives or launching clients.
use super::{game_title, provider, LibraryGame};
use crate::{broker, discovery, rules::basename, storage};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use winreg::{enums::*, RegKey};

const CUSTOM: &str = "extra-games.json";
static RESCAN: AtomicBool = AtomicBool::new(false);

pub(super) fn rescan_requested() -> bool {
    RESCAN.swap(false, Ordering::Relaxed)
}

pub(crate) fn request_rescan() {
    RESCAN.store(true, Ordering::Relaxed);
}

fn custom_title(app: &str) -> Option<&str> {
    let file = Path::new(app);
    let exe = basename(app).to_ascii_lowercase();
    if !exe.ends_with(".exe")
        || super::stores::is_helper(&exe)
        || !crate::rules::valid_app(app)
        || !super::stores::local_folder(file.parent()?)
        || !local(file)
        || !file.is_file()
    {
        return None;
    }
    #[cfg(debug_assertions)]
    if let Some(root) = std::env::var_os("WINARTER_TEST_ROOT") {
        if !file.starts_with(root) {
            return None;
        }
    }
    if let Some(title) = game_title(app) {
        return Some(title);
    }
    file.file_stem()?
        .to_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 240)
}

// The catalog is independent of routing policy. Adding or removing an entry
// never starts a program and never edits the user's proxy configuration.
pub(crate) fn manage(req: &Value) -> Result<Value> {
    let action = req["action"].as_str().unwrap_or("");
    if action != "refresh" {
        let path = req["app"]
            .as_str()
            .context("请选择游戏主程序")?
            .replace('/', r"\");
        let _lock = broker::single("game-library.lock")?;
        let mut games: Vec<String> = storage::load(CUSTOM)?;
        match action {
            "add" => {
                ensure!(
                    custom_title(&path).is_some(),
                    "请选择本机游戏主程序，跳过启动器、安装程序和辅助组件"
                );
                if !games.iter().any(|s| s.eq_ignore_ascii_case(&path)) {
                    ensure!(games.len() < 512, "手动添加的游戏过多");
                    games.push(path);
                }
            }
            "remove" => games.retain(|s| !s.eq_ignore_ascii_case(&path)),
            _ => anyhow::bail!("未知的游戏库操作"),
        }
        storage::save(CUSTOM, &games)?;
    }
    broker::call(&json!({"op":"rescanGames"}))
}

#[derive(Default)]
pub(super) struct Library {
    pub clients: Vec<(String, String)>,
    pub games: Vec<LibraryGame>,
    pub unresolved: Vec<String>,
}

pub(super) fn local(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    path.is_absolute()
        && !path.to_string_lossy().starts_with(['\\', '/'])
        && !path.components().any(|c| c == Component::ParentDir)
        && path
            .symlink_metadata()
            .is_ok_and(|m| m.file_attributes() & 0x400 == 0)
}

pub(super) fn read(path: &Path) -> Option<String> {
    if !local(path) {
        return None;
    }
    let f = fs::File::open(path).ok()?;
    if f.metadata().ok()?.len() > 512_000 {
        return None;
    }
    let mut s = String::new();
    f.take(512_001).read_to_string(&mut s).ok()?;
    (s.len() <= 512_000).then_some(s)
}
fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let mut parts = line.split('"');
    let _ = parts.next()?;
    if !parts.next()?.eq_ignore_ascii_case(key) {
        return None;
    }
    if !parts.next()?.trim().is_empty() {
        return None;
    }
    parts
        .next()
        .filter(|s| !s.is_empty() && s.len() < 1024 && !s.chars().any(char::is_control))
}

pub(super) fn client_name(path: &str, title: &str) -> Option<String> {
    let title = title.trim();
    let lower = title.to_lowercase();
    let exe = basename(path).to_ascii_lowercase();
    if !exe.ends_with(".exe")
        || [
            "unins",
            "installer",
            "setup",
            "uninstall",
            "helper",
            "updater",
            "crash",
            "reporter",
            "repair",
            "clear",
            "webview",
            "cef",
        ]
        .iter()
        .any(|w| exe.contains(w))
    {
        return None;
    }
    if let Some(name) = provider(path) {
        return Some(name.into());
    }
    if title.chars().count() > 80
        || title.chars().any(char::is_control)
        || [
            "下载",
            "浏览器",
            "鼠标",
            "视频",
            "内存",
            "网盘",
            "网页",
            "显卡",
            "清理",
            "硬件",
            "磁盘",
            "cpu",
            "文件",
            "系统",
            "启动",
            "虚拟机",
            "驱动",
            "助手组件",
            "卸载",
            "安装程序",
            "download",
            "browser",
            "updater",
            "installer",
            "graphics",
            "fps booster",
        ]
        .iter()
        .any(|s| lower.contains(s))
    {
        return None;
    }
    let compact = stem(&lower);
    if [
        "加速器",
        "游戏加速",
        "网游加速",
        "gameaccelerator",
        "gamebooster",
        "gamingvpn",
        "gamenetworkbooster",
        "exitlag",
        "gearupbooster",
        "lagofast",
        "wtfast",
    ]
    .iter()
    .any(|s| compact.contains(s))
    {
        return Some(title.to_owned());
    }
    None
}

// Installation records sometimes point at the uninstaller, an icon or a
// background service. These may own traffic but should never be launched.
pub(super) fn launcher_name(path: &str, title: &str) -> Option<String> {
    let exe = basename(path).to_ascii_lowercase();
    if [
        "service", "engine", "plugin", "daemon", "driver", "tunnel", "proxy", "core.exe",
    ]
    .iter()
    .any(|s| exe.contains(s))
    {
        return None;
    }
    client_name(path, title)
}

// Only examine roots explicitly registered as accelerators. Never guess at
// an arbitrary EXE in a shared folder when there is no usable DisplayIcon.
pub(crate) fn installed_client(root: &str, title: &str) -> Option<String> {
    client_name("client.exe", title)?;
    let dir = Path::new(root);
    if !local(dir) || dir.parent().is_none() {
        return None;
    }
    let mut candidates = Vec::new();
    for f in fs::read_dir(dir).ok()?.take(256).flatten() {
        let p = f.path();
        let Some(name) = p.file_name().and_then(|x| x.to_str()) else {
            continue;
        };
        if launcher_name(name, title).is_none() || !local(&p) || !p.is_file() {
            continue;
        }
        let brand = stem(&name[..name.len() - 4]);
        if provider(name).is_some()
            || (brand.chars().count() >= 2 && stem(title).starts_with(&brand))
            || client_name(name, name).is_some()
        {
            candidates.push(p);
        }
    }
    (candidates.len() == 1)
        .then(|| candidates[0].to_str().map(String::from))
        .flatten()
}

fn stem(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

// Prefer verified executables. A launcher or anti-cheat stub is not the game.
pub(super) fn game_binary(dir: &Path, name: &str, folder: &str) -> Option<PathBuf> {
    select_binary(dir, name, folder, false)
}

fn select_binary(dir: &Path, name: &str, folder: &str, unique_only: bool) -> Option<PathBuf> {
    if !local(dir) {
        return None;
    }
    let fallback = [stem(name), stem(folder)];
    let mut exact = Vec::new();
    let mut candidates = Vec::new();
    let mut shipping = HashSet::new();
    let mut unity = HashSet::new();
    let mut folders: Vec<PathBuf> = [
        "",
        "game/bin/win64",
        "Binaries/Win64",
        "Binaries",
        "bin/win64",
        "bin/x64",
        "bin",
        "Game",
        "Win64",
        "x64",
        "retail",
        "_retail_",
        "_classic_",
        "live",
        "live/ShooterGame/Binaries/Win64",
        "Content",
        "Content/Binaries/Win64",
        "bin64",
    ]
    .iter()
    .map(|sub| dir.join(sub))
    .collect();
    // Unreal games often ship a small bootstrapper in the root. The actual
    // game image lives at <project>/Binaries/Win64, even for unknown titles.
    if let Ok(items) = fs::read_dir(dir) {
        for f in items
            .flatten()
            .take(128)
            .filter(|f| f.file_type().is_ok_and(|t| t.is_dir()))
            .take(24)
        {
            if local(&f.path()) && !f.file_name().eq_ignore_ascii_case("Engine") {
                folders.push(f.path().join("Binaries/Win64"));
            }
        }
    }
    for base in folders {
        let mut current = dir.to_path_buf();
        if !base.strip_prefix(dir).ok()?.components().all(|part| {
            current.push(part);
            local(&current)
        }) {
            continue;
        }
        let Ok(files) = fs::read_dir(&base) else {
            continue;
        };
        for f in files.flatten().take(650) {
            let exe = f.file_name().to_string_lossy().into_owned();
            if !exe.to_ascii_lowercase().ends_with(".exe")
                || !f.file_type().is_ok_and(|t| t.is_file())
            {
                continue;
            }
            let lower = exe.to_ascii_lowercase();
            if super::stores::is_helper(&lower)
                || ["launch", "config", "server"]
                    .iter()
                    .any(|s| lower.contains(s))
                || !local(&f.path())
            {
                continue;
            }
            if game_title(&exe).is_some() {
                candidates.push(f.path());
            } else if lower.ends_with("-win64-shipping.exe") {
                shipping.insert(f.path());
            } else if super::stores::unity_game(&f.path()) {
                unity.insert(f.path());
            } else if fallback.contains(&stem(&exe[..exe.len() - 4])) {
                exact.push(f.path())
            }
        }
    }
    if unique_only {
        // Epic's LaunchExecutable sometimes names a bootstrapper. Unlike
        // a normal manifest entry it gives us no reason to pick one edition
        // over a second plausible main executable in the same folder.
        let mut paths = candidates
            .into_iter()
            .chain(shipping)
            .chain(unity)
            .chain(exact);
        let first = paths.next()?;
        return paths.all(|p| p == first).then_some(first);
    }
    candidates.sort_by_key(|p| {
        let lower = p.to_string_lossy().to_ascii_lowercase();
        (
            !lower.ends_with("-win64-shipping.exe"),
            !lower.ends_with("r5apex_dx12.exe"),
            p.clone(),
        )
    });
    candidates.into_iter().next().or_else(|| {
        if shipping.len() == 1 {
            shipping.into_iter().next()
        } else if unity.len() == 1 {
            unity.into_iter().next()
        } else {
            exact.pop()
        }
    })
}

impl Library {
    pub fn scan() -> Self {
        let mut lib = Self::default();
        if let Ok(custom) = storage::load::<Vec<String>>(CUSTOM) {
            for app in custom.into_iter().take(512) {
                if let Some(name) = custom_title(&app) {
                    lib.add_game(Path::new(&app), name, "手动添加");
                }
            }
        }
        if cfg!(debug_assertions) && std::env::var_os("WINARTER_TEST_ROOT").is_some() {
            return lib;
        }
        let mut stores = super::stores::Stores::default();
        let installed = discovery::installed_with(|name, root, uninstall| {
            stores.registered(name, root, uninstall);
        });
        stores.scan(&mut lib);
        for a in installed.into_values() {
            if let Some(name) = launcher_name(&a.path, &a.name) {
                lib.clients.push((a.path, name))
            } else if let Some(name) = game_title(&a.path) {
                lib.add_game(Path::new(&a.path), name, "已安装");
            }
        }
        lib.clients
            .sort_by_key(|(app, name)| (name.to_owned(), app.to_lowercase()));
        let mut roots = HashSet::new();
        for (hive, item) in [
            (HKEY_CURRENT_USER, "SteamPath"),
            (HKEY_LOCAL_MACHINE, "InstallPath"),
        ] {
            for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
                let Ok(key) = RegKey::predef(hive)
                    .open_subkey_with_flags(r"Software\Valve\Steam", KEY_READ | view)
                else {
                    continue;
                };
                if let Ok(s) = key.get_value::<String, _>(item) {
                    roots.insert(PathBuf::from(s.replace('/', r"\")));
                }
            }
        }
        lib.steam(roots);
        if let Some(dir) = std::env::var_os("ProgramData") {
            lib.epic(&PathBuf::from(dir).join(r"Epic\EpicGamesLauncher\Data\Manifests"));
        }
        lib.games.sort_by_key(|g| g.name.to_lowercase());
        lib
    }
    pub(super) fn add_game(&mut self, path: &Path, name: &str, source: &str) {
        if name.trim().is_empty()
            || name.len() > 240
            || name.chars().any(char::is_control)
            || !local(path)
            || !path.is_file()
        {
            return;
        }
        let app = path.to_string_lossy().replace('/', r"\");
        if !app.to_ascii_lowercase().ends_with(".exe")
            || !crate::rules::valid_app(&app)
            || self.games.iter().any(|g| g.app.eq_ignore_ascii_case(&app))
        {
            return;
        }
        self.games.push(LibraryGame {
            name: name.into(),
            app,
            source: source.into(),
            running: false,
        });
    }
    fn steam(&mut self, roots: HashSet<PathBuf>) {
        let mut libs = HashSet::new();
        for root in roots {
            let dir = root.join("steamapps");
            if !local(&dir) {
                continue;
            }
            if let Some(vdf) = read(&dir.join("libraryfolders.vdf")) {
                for path in vdf.lines().filter_map(|s| field(s, "path")).take(40) {
                    let p = PathBuf::from(path.replace(r"\\", r"\")).join("steamapps");
                    if local(&p) {
                        libs.insert(p);
                    }
                }
            }
            libs.insert(dir);
        }
        for lib in libs {
            let Ok(items) = fs::read_dir(&lib) else {
                continue;
            };
            for item in items.flatten().take(1024) {
                let file = item.file_name().to_string_lossy().to_ascii_lowercase();
                if !file.starts_with("appmanifest_") || !file.ends_with(".acf") {
                    continue;
                }
                let Some(text) = read(&item.path()) else {
                    continue;
                };
                let get = |k: &str| text.lines().find_map(|s| field(s, k));
                let (Some(name), Some(folder)) = (get("name"), get("installdir")) else {
                    continue;
                };
                if folder.contains(['\\', '/', ':'])
                    || matches!(folder, "." | "..")
                    || get("appid") == Some("228980")
                {
                    continue;
                }
                let dir = lib.join("common").join(folder);
                if !local(&dir) {
                    continue;
                }
                if let Some(path) = game_binary(&dir, name, folder) {
                    let app = path.to_string_lossy();
                    self.add_game(&path, game_title(&app).unwrap_or(name), "Steam");
                }
            }
        }
    }
    fn epic(&mut self, folder: &Path) {
        if !local(folder) {
            return;
        }
        let Ok(files) = fs::read_dir(folder) else {
            return;
        };
        for entry in files.flatten().take(512) {
            let item = entry.path();
            if item.extension().is_none_or(|ext| ext != "item") {
                continue;
            }
            let Some(raw) = read(&item) else { continue };
            let Ok(data) =
                serde_json::from_str::<serde_json::Value>(raw.trim_start_matches('\u{feff}'))
            else {
                continue;
            };
            if data["bIsIncompleteInstall"] == true || data["bIsApplication"] == false {
                continue;
            }
            let (Some(name), Some(root), Some(rel)) = (
                data["DisplayName"].as_str(),
                data["InstallLocation"].as_str(),
                data["LaunchExecutable"].as_str(),
            ) else {
                continue;
            };
            if Path::new(rel)
                .components()
                .any(|x| !matches!(x, Component::Normal(_)))
            {
                continue;
            }
            let root = Path::new(root);
            let p = root.join(rel);
            let name = game_title(rel).unwrap_or(name);
            let filename = basename(rel).to_ascii_lowercase();
            if !super::stores::is_helper(&filename) {
                self.add_game(&p, name, "Epic");
                continue;
            }
            let hint = filename
                .split_once("_eac")
                .map(|s| s.0)
                .or_else(|| filename.strip_suffix("_be.exe"))
                .or_else(|| root.file_name()?.to_str())
                .unwrap_or_default();
            if let Some(path) = select_binary(root, name, hint, true) {
                self.add_game(&path, name, "Epic");
            } else if local(root)
                && !name.trim().is_empty()
                && name.len() <= 240
                && !name.chars().any(char::is_control)
                && !self
                    .games
                    .iter()
                    .any(|g| Path::new(&g.app).starts_with(root))
                && !self.unresolved.iter().any(|n| n == name)
            {
                self.unresolved.push(name.to_owned());
            }
        }
    }
    pub fn by_name(&self) -> HashMap<String, Option<&LibraryGame>> {
        let mut by_name = HashMap::new();
        for g in &self.games {
            by_name
                .entry(basename(&g.app).to_lowercase())
                .and_modify(|f| *f = None)
                .or_insert(Some(g));
        }
        by_name
    }
    pub fn client(&self, app: &str) -> Option<&(String, String)> {
        // A protected process may expose just a filename. That is enough
        // for display, never for choosing which installation to control.
        if !Path::new(app).is_absolute() {
            return None;
        }
        let mut matches = self
            .clients
            .iter()
            .filter(|(p, _)| p.eq_ignore_ascii_case(app));
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    }
    pub fn engine(&self, app: &str) -> Option<&(String, String)> {
        let exe = basename(app).to_ascii_lowercase();
        if ![
            "engine",
            "tunnel",
            "accelerat",
            "service",
            "accel",
            "boost",
            "jiasu",
            "加速",
        ]
        .iter()
        .any(|x| exe.contains(x))
        {
            return None;
        }
        let path = Path::new(app);
        let mut matches = self.clients.iter().filter(|(client, title)| {
            let Some(folder) = Path::new(client).parent() else {
                return false;
            };
            // A shared installation root (e.g. C:\Program Files) is not proof.
            folder.components().count() >= 3
                && path.starts_with(folder)
                && path != Path::new(client)
                && provider(app).is_none_or(|name| name == title)
                && client_name(app, title).is_some()
        });
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    }
    pub fn launcher(&self, app: &str) -> Option<&str> {
        self.client(app)
            .or_else(|| self.engine(app))
            .map(|(path, _)| path.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_portable_accelerator_never_controls_another_installation_by_name() {
        let first = r"C:\Tools\UU\UU.exe";
        let second = r"D:\Tools\UU\UU.exe";
        let mut lib = Library {
            clients: vec![(first.into(), "网易 UU".into())],
            ..Default::default()
        };
        assert_eq!(lib.launcher(r"C:\Tools\UU\UUEngine.exe"), Some(first));
        assert_eq!(lib.launcher(r"D:\Portable\UUEngine.exe"), None);
        assert_eq!(lib.launcher(r"D:\Portable\UU.exe"), None);
        assert_eq!(lib.launcher("UU.exe"), None);
        assert_eq!(lib.launcher(r"C:\Tools\UU\ExitLagService.exe"), None);
        lib.clients.push((second.into(), "网易 UU".into()));
        assert_eq!(lib.launcher(r"C:\Tools\UU\UU.exe"), Some(first));
        assert_eq!(lib.launcher(r"D:\Tools\UU\UUEngine.exe"), Some(second));
        assert_eq!(lib.launcher(r"D:\Portable\UUEngine.exe"), None);
    }

    #[test]
    fn manual_entries_need_a_real_game_file_and_skip_launchers_and_helpers() {
        let dir = tempfile::tempdir().unwrap();
        for file in [
            "Quest.exe",
            "DemoLauncher.exe",
            "NovaSetup.exe",
            "unins000.exe",
            "GuardService.exe",
            "UU.exe",
            "foo.cmd",
            "Ghost.exe",
        ] {
            let path = dir.path().join(file);
            if file != "Ghost.exe" {
                fs::write(&path, []).unwrap();
            }
            assert_eq!(
                custom_title(path.to_str().unwrap()),
                (file == "Quest.exe").then_some("Quest"),
                "{file}"
            );
        }
    }

    #[test]
    fn detects_new_products_and_skips_installers_and_unrelated_acceleration() {
        for title in [
            "示例网游加速器",
            "Sample Game Accelerator",
            "Extra GameBooster",
            "New Gaming VPN",
        ] {
            assert_eq!(client_name("Extra.exe", title).as_deref(), Some(title));
        }
        for (exe, title) in [
            ("setup.exe", "UU 加速器"),
            ("browser.exe", "浏览器加速器"),
            ("Download.exe", "下载加速器"),
            ("Helper.exe", "新游戏加速器"),
            ("Video.exe", "视频加速器"),
            ("speed.exe", "GPU FPS Booster"),
            ("Games.exe", "游戏中心"),
            ("User.exe", "安装程序加速器"),
        ] {
            assert_eq!(client_name(exe, title), None);
        }
        assert_eq!(client_name("UUEngine.exe", "").as_deref(), Some("网易 UU"));
        assert_eq!(launcher_name("UUEngine.exe", "网易 UU"), None);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        for name in ["unins000.exe", "Nova.exe", "NovaEngine.exe", "settings.exe"] {
            fs::write(dir.path().join(name), []).unwrap();
        }
        let name = "Nova 游戏加速器";
        let exe = installed_client(root, name).unwrap();
        assert_eq!(basename(&exe), "Nova.exe");
        let lib = Library {
            clients: vec![(exe, name.into())],
            ..Default::default()
        };
        assert!(lib
            .engine(dir.path().join("NovaEngine.exe").to_str().unwrap())
            .is_some());
        assert!(lib
            .engine(dir.path().join("settings.exe").to_str().unwrap())
            .is_none());
        assert!(lib.engine(r"D:\SomewhereElse\Service.exe").is_none());
        assert_eq!(installed_client(root, "Nova Office"), None);
        fs::write(dir.path().join("Nova游戏加速器.exe"), []).unwrap();
        assert_eq!(installed_client(root, name), None);
    }

    #[test]
    fn epic_import_never_binds_helpers_and_needs_one_real_candidate() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let manifests = root.join("Epic");
        fs::create_dir(&manifests).unwrap();
        let add = |name: &str, exe: &str, files: &[&str]| {
            let install = root.join(name);
            fs::create_dir(&install).unwrap();
            for f in files {
                fs::write(install.join(f), []).unwrap();
            }
            fs::write(
                manifests.join(format!("{name}.item")),
                serde_json::json!({
                    "DisplayName":name,"InstallLocation":install,"LaunchExecutable":exe
                })
                .to_string(),
            )
            .unwrap();
        };
        add("Normal", "Normal.exe", &["Normal.exe"]);
        add("Missing", "Missing.exe", &[]);
        add("Foo", "Foo_BE.exe", &["Foo_BE.exe", "Foo.exe"]);
        add("Bar", "Bar_EAC.exe", &["Bar_EAC.exe"]);
        add(
            "Quest",
            "Launcher.exe",
            &["Launcher.exe", "Quest-Win64-Shipping.exe"],
        );
        add(
            "Choice",
            "Launcher.exe",
            &["Launcher.exe", "cs2.exe", "TslGame.exe"],
        );
        let mut library = Library::default();
        library.epic(&manifests);
        let names = library.by_name();
        assert_eq!(names.len(), 3);
        for exe in ["normal.exe", "foo.exe", "quest-win64-shipping.exe"] {
            assert_eq!(names[exe].unwrap().source, "Epic");
        }
        library.unresolved.sort();
        assert_eq!(library.unresolved, ["Bar", "Choice"]);
    }

    #[test]
    fn discovers_real_library_layouts_without_installers_traversal_or_ambiguous_names() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let put = |p: &str, content: &str| {
            let path = root.join(p);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        };
        let second = root.join("Extra");
        put(
            "Steam/steamapps/libraryfolders.vdf",
            &format!(
                "\"path\" \"{}\"",
                second.to_string_lossy().replace('\\', r"\\")
            ),
        );
        put(
            "Extra/steamapps/appmanifest_730.acf",
            "\"name\" \"Counter-Strike 2\"\n\"installdir\" \"Game\"",
        );
        put("Extra/steamapps/common/Game/game/bin/win64/cs2.exe", "");
        put("Extra/steamapps/common/Game/launcher.exe", "");
        put(
            "Extra/steamapps/appmanifest_1.acf",
            "\"name\" \"Ignored\"\n\"installdir\" \"..\"",
        );
        put(
            "Steam/steamapps/appmanifest_2.acf",
            "\"name\" \"My Title\"\n\"installdir\" \"Title\"",
        );
        put("Steam/steamapps/common/Title/MyTitle.exe", "");
        put(
            "Steam/steamapps/appmanifest_3.acf",
            "\"name\" \"Old\"\n\"installdir\" \"Old\"",
        );
        put("Steam/steamapps/common/Old/StartLauncher.exe", "");
        put(
            "Steam/steamapps/appmanifest_4.acf",
            "\"name\" \"Example\"\n\"installdir\" \"Example\"",
        );
        put("Steam/steamapps/common/Example/Example.exe", "");
        put(
            "Steam/steamapps/common/Example/Alpha/Binaries/Win64/Alpha-Win64-Shipping.exe",
            "",
        );
        put(
            "Steam/steamapps/common/Example/Engine/Binaries/Win64/Worker-Win64-Shipping.exe",
            "",
        );
        put("Game/MyTitle.exe", "");
        let item = |rel: &str| {
            serde_json::json!({"InstallLocation":root.join("Game"),"DisplayName":"Other Game","LaunchExecutable":rel}).to_string()
        };
        put("Epic/one.item", &item("MyTitle.exe"));
        put(
            "Epic/wrong.item",
            &item("../Steam/steamapps/common/Title/MyTitle.exe"),
        );
        put("Epic/incomplete.item", &item("Missing.exe"));
        let mut lib = Library::default();
        lib.steam([root.join("Steam")].into());
        assert_eq!(lib.games.len(), 3);
        assert_eq!(
            lib.by_name()["alpha-win64-shipping.exe"].unwrap().name,
            "Example"
        );
        assert_eq!(lib.by_name()["cs2.exe"].unwrap().source, "Steam");
        lib.epic(&root.join("Epic"));
        assert_eq!(lib.games.len(), 4);
        assert!(lib.games.iter().any(|g| g.source == "Epic"));
        assert!(lib.by_name()["mytitle.exe"].is_none());
        assert!(!local(Path::new(r"\\host\share\Game.exe")));
    }
}
