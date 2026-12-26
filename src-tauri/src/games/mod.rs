//! Game traffic is attributed only by a game↔accelerator socket pair or
//! a validated accelerator session. Never use an unqualified port as a key.
#[cfg(any(windows, test))]
mod gu_guai;
#[cfg(windows)]
mod launch;
#[cfg(windows)]
mod library;
#[cfg(windows)]
mod products;
mod routes;
#[cfg(windows)]
mod stores;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use launch::client;
#[cfg(windows)]
pub(crate) use library::{installed_client, manage, request_rescan};
#[cfg(windows)]
pub(crate) use routes::Inherited;
pub(crate) use routes::{inherited, Routes};

use crate::rules::{basename, Rule};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

// Shared across consecutive snapshots of the same scanner, never persisted.
// A lingering connection must not transfer to a new process when Windows
// reuses the old PID or local port.
type Claims = HashMap<String, String>;
type LiveClaims = Arc<Mutex<Claims>>;
fn belongs_to(claims: &Claims, c: &Value, instance: &str) -> bool {
    c["id"]
        .as_str()
        .and_then(|id| claims.get(id))
        .is_none_or(|owner| owner == instance)
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct LibraryGame {
    pub name: String,
    pub app: String,
    pub source: String,
    pub running: bool,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    pub accelerators: Vec<Accelerator>,
    pub games: Vec<LibraryGame>,
    pub unresolved: Vec<String>,
    #[serde(skip)]
    claims: LiveClaims,
    #[cfg(windows)]
    #[serde(skip)]
    udp: windows::DatagramOwners,
}
impl Report {
    pub fn devices(&self, conns: &mut [Value]) -> Vec<Accelerator> {
        let mut devices = self.accelerators.clone();
        let mut claims = self.claims.lock().unwrap_or_else(|e| e.into_inner());
        if !claims.is_empty() && !conns.is_empty() {
            let live: HashSet<_> = conns.iter().filter_map(|c| c["id"].as_str()).collect();
            claims.retain(|id, _| live.contains(id.as_str()));
        }
        #[cfg(windows)]
        self.udp.attach(&mut devices, conns, &claims);
        assign(&mut devices, conns, &mut claims);
        devices
    }
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct Accelerator {
    pub name: String,
    pub app: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub launcher: String,
    pub running: bool,
    pub ambiguous: bool,
    pub games: Vec<Game>,
}
#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct Game {
    pub name: String,
    pub app: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub instance: String,
    pub links: Vec<Link>,
    pub ports: Vec<Relay>,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub network: &'static str,
    pub family: u64,
    pub game_port: u16,
    pub accelerator_port: u16,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Relay {
    pub network: &'static str,
    pub port: u16,
    pub active: bool,
}

#[cfg(any(windows, test))]
pub(super) fn provider(exe: &str) -> Option<&'static str> {
    Some(match basename(exe).to_ascii_lowercase().as_str() {
        "guguai.exe" => "古怪加速器",
        "uu.exe" | "uuengine.exe" | "uuplugin.exe" | "uuaccel.exe" => "网易 UU",
        "leigod.exe" | "leigod_accelerator.exe" | "leigodacc.exe" => "雷神加速器",
        "qiyou.exe" | "qiyouaccelerator.exe" | "qiyouclient.exe" => "奇游加速器",
        "xunyou.exe" | "xunyougame.exe" | "xunyouaccelerator.exe" => "迅游加速器",
        "golink.exe" | "golinkclient.exe" => "GoLink",
        "lagofast.exe" | "lagofastclient.exe" => "LagoFast",
        "exitlag.exe" | "exitlagservice.exe" => "ExitLag",
        "gearupbooster.exe" | "gearup_booster.exe" => "GearUP",
        "akaccelerator.exe" | "akjiasu.exe" => "AK 加速器",
        "biubiu.exe" | "biubiubooster.exe" => "biubiu 加速器",
        "xyacc.exe" | "xunyouacc.exe" => "迅游加速器",
        "nnaccelerator.exe" => "NN 加速器",
        "bohe.exe" | "boheaccelerator.exe" => "薄荷加速器",
        "wtfast.exe" => "WTFast",
        "mudfish.exe" | "mudrun.exe" => "Mudfish",
        "qnetaccelerator.exe" | "qgameassist.exe" => "腾讯网游加速器",
        "baomiao.exe" | "baomiaoaccelerator.exe" => "暴喵加速器",
        "wegameaccelerator.exe" => "WeGame 加速器",
        "heiheiacc.exe" | "heyboxaccelerator.exe" => "小黑盒加速器",
        _ => return None,
    })
}

#[cfg(any(windows, test))]
fn game_title(exe: &str) -> Option<&'static str> {
    Some(match basename(exe).to_ascii_lowercase().as_str() {
        "r5apex.exe" | "r5apex_dx12.exe" => "Apex 英雄",
        "cs2.exe" => "Counter-Strike 2",
        "tslgame.exe" => "PUBG",
        "valorant-win64-shipping.exe" => "无畏契约",
        "deltaforceclient-win64-shipping.exe" | "deltaforceclient.exe" => "三角洲行动",
        "league of legends.exe" => "英雄联盟",
        "overwatch.exe" => "守望先锋",
        "dota2.exe" => "Dota 2",
        "fortniteclient-win64-shipping.exe" => "堡垒之夜",
        "rainbowsix.exe" | "rainbowsix_dx11.exe" | "rainbowsix_be.exe" => "彩虹六号",
        "destiny2.exe" => "命运 2",
        "gta5.exe" | "gta5_enhanced.exe" => "GTA V",
        "eldenring.exe" => "艾尔登法环",
        "cod.exe" | "modernwarfare.exe" => "使命召唤",
        "bf2042.exe" => "战地 2042",
        "narakabladepoint.exe" => "永劫无间",
        "worldofwarcraft.exe" | "wow.exe" => "魔兽世界",
        "rocketleague.exe" => "火箭联盟",
        "genshinimpact.exe" | "yuanshen.exe" => "原神",
        "starrail.exe" => "崩坏：星穹铁道",
        "rustclient.exe" => "Rust",
        "escapefromtarkov.exe" => "逃离塔科夫",
        "tarkovarenaclient.exe" => "逃离塔科夫竞技场",
        "fc25.exe" => "EA Sports FC 25",
        "fc26.exe" => "EA Sports FC 26",
        "deadlock.exe" => "Deadlock",
        "nms.exe" => "无人深空",
        "warframe.x64.exe" => "Warframe",
        "bf1.exe" => "战地 1",
        "bfv.exe" => "战地 5",
        "bf6.exe" => "战地 6",
        "rainbowsix_vulkan.exe" => "彩虹六号",
        "marvel-win64-shipping.exe" => "漫威争锋",
        "palworld-win64-shipping.exe" => "幻兽帕鲁",
        "helldivers2.exe" => "绝地潜兵 2",
        "bf4.exe" => "战地 4",
        "diablo iv.exe" => "暗黑破坏神 IV",
        "starcraft.exe" | "sc2_x64.exe" => "星际争霸",
        "wutheringwaves.exe" => "鸣潮",
        "tfttencentclient-win64-shipping.exe" => "云顶之弈",
        "zenlesszonezero.exe" => "绝区零",
        "bh3.exe" | "bh3oversea.exe" => "崩坏 3",
        "wowclassic.exe" => "魔兽世界怀旧服",
        "hearthstone.exe" => "炉石传说",
        "diablo iii64.exe" => "暗黑破坏神 III",
        "d2r.exe" => "暗黑破坏神 II 重制版",
        "warcraft iii.exe" => "魔兽争霸 III",
        "heroesofthestorm_x64.exe" => "风暴英雄",
        "ffxiv_dx11.exe" => "最终幻想 XIV",
        "crossfire.exe" => "穿越火线",
        "dnf.exe" => "地下城与勇士",
        "minecraft.windows.exe" => "Minecraft",
        "robloxplayerbeta.exe" => "Roblox",
        "worldoftanks.exe" => "坦克世界",
        "worldofwarships.exe" => "战舰世界",
        "aces.exe" => "战争雷霆",
        "rdr2.exe" => "荒野大镖客 2",
        "pathofexile.exe" | "pathofexile_x64.exe" => "流放之路",
        "pathofexile2.exe" | "pathofexile2_x64.exe" => "流放之路 2",
        "lostark.exe" => "命运方舟",
        "dfmclient-win64-shipping.exe" => "三角洲行动",
        "bf3.exe" => "战地 3",
        "forzahorizon5.exe" => "极限竞速：地平线 5",
        "haloinfinite.exe" => "光环：无限",
        _ => return None,
    })
}

#[cfg(any(windows, test))]
fn agrees(exe: &str, session: &str) -> bool {
    let Some(name) = game_title(exe) else {
        return false;
    };
    let title = session.trim().to_lowercase().replace([' ', '™', '®'], "");
    name.to_lowercase().replace(' ', "") == title
        || matches!(
            (name, title.as_str()),
            ("Apex 英雄", "apex" | "apexlegends" | "apex英雄")
                | (
                    "Counter-Strike 2",
                    "cs2" | "反恐精英2" | "反恐精英:全球攻势" | "csgo"
                )
                | ("PUBG", "绝地求生" | "pubg:绝地求生" | "pubg:battlegrounds")
                | ("无畏契约", "valorant" | "瓦罗兰特")
                | ("三角洲行动", "deltaforce")
                | ("英雄联盟", "lol" | "leagueoflegends")
                | ("守望先锋", "守望先锋2" | "overwatch2" | "overwatch")
                | (
                    "彩虹六号",
                    "彩虹六号：围攻" | "彩虹六号围攻" | "rainbowsixsiege"
                )
                | ("GTA V", "gta5" | "gtaonline")
                | ("战地 2042", "battlefield2042")
                | ("命运 2", "destiny2")
                | ("火箭联盟", "rocketleague")
        )
}

#[derive(Default)]
pub struct Scanner {
    #[cfg(windows)]
    windows: windows::Scanner,
}
impl Scanner {
    pub fn scan(&mut self) -> Report {
        #[cfg(windows)]
        return self.windows.scan();
        #[cfg(not(windows))]
        Report::default()
    }
}

// A strict path takes precedence whenever both sources provide a full path.
// Some elevated games only reveal their filename via the process table.
pub(super) fn same_process(a: &str, b: &str) -> bool {
    !a.is_empty()
        && !b.is_empty()
        && (a.eq_ignore_ascii_case(b)
            || ((!a.contains(['\\', '/']) || !b.contains(['\\', '/']))
                && basename(a).eq_ignore_ascii_case(basename(b))))
}

fn port(value: &Value) -> Option<u16> {
    value
        .as_u64()
        .and_then(|v| u16::try_from(v).ok())
        .filter(|v| *v > 0)
}
fn mark_instance(claims: &mut Claims, c: &mut Value, game: &Game) {
    c["gameApp"] = json!(game.app);
    c["gameName"] = json!(game.name);
    if !game.instance.is_empty() {
        c["gameInstance"] = json!(game.instance);
        if let Some(id) = c["id"].as_str().filter(|s| !s.is_empty()) {
            claims
                .entry(id.to_owned())
                .or_insert_with(|| game.instance.clone());
        }
    }
}

fn assign(providers: &mut [Accelerator], conns: &mut [Value], claims: &mut Claims) {
    // Use a full observed path for a protected game only if it is unique.
    for game in providers.iter_mut().flat_map(|p| &mut p.games) {
        if game.app.contains(['/', '\\']) {
            continue;
        }
        let mut paths = conns
            .iter()
            .filter_map(|c| c["app"].as_str())
            .filter(|s| s.contains(['/', '\\']) && same_process(&game.app, s));
        if let Some(path) = paths.next() {
            if paths.all(|other| path.eq_ignore_ascii_case(other)) {
                game.app = path.to_string();
            }
        }
    }
    for c in conns {
        let Some(dst) = port(&c["destinationPort"]) else {
            continue;
        };
        let Some(network) = c["network"].as_str() else {
            continue;
        };
        let Some(app) = c["app"].as_str() else {
            continue;
        };
        if let Some(family) = c["loopback"].as_u64() {
            let Some(src) = port(&c["sourcePort"]) else {
                continue;
            };
            let mut matches = providers
                .iter()
                .filter(|p| p.running)
                .flat_map(|p| p.games.iter().map(move |g| (p, g)))
                .filter(|(_, g)| {
                    same_process(&g.app, app)
                        && g.links.iter().any(|l| {
                            l.family == family
                                && l.network == network
                                && l.game_port == src
                                && l.accelerator_port == dst
                        })
                });
            if let Some((p, g)) = matches.next() {
                if matches.next().is_none() && belongs_to(claims, c, &g.instance) {
                    mark_instance(claims, c, g);
                    c["accelerator"] = json!(p.name);
                    c["relayApp"] = json!(p.app);
                }
            }
            continue;
        }
        let mut owners = providers
            .iter_mut()
            .filter(|p| p.running && same_process(&p.app, app));
        let Some(owner) = owners.next() else { continue };
        if owners.next().is_some() || owner.ambiguous || owner.games.len() != 1 {
            continue;
        }
        let game = &mut owner.games[0];
        if !belongs_to(claims, c, &game.instance) {
            continue;
        }
        let Some(relay) = game
            .ports
            .iter_mut()
            .find(|r| r.network == network && r.port == dst)
        else {
            continue;
        };
        relay.active = true;
        // Preserve the real owner for browser policy, filtering and reconnect.
        mark_instance(claims, c, game);
        c["accelerator"] = json!(owner.name);
    }
}

pub fn game_rule<'a>(rules: &'a [Rule], app: &str) -> Option<&'a Rule> {
    rules
        .iter()
        .find(|r| r.domain.is_empty() && r.matches(app, ""))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_game_and_accelerator_names_only() {
        assert!(agrees(r"C:\Games\r5apex_dx12.exe", "APEX 英雄"));
        assert!(agrees("cs2.exe", "CS2"));
        assert!(!agrees("cs2.exe", "cs2其他"));
        assert!(provider("GuGuaiWebHelper.exe").is_none());
        assert!(provider("gglauncher.exe").is_none());
        assert!(provider("Setup.exe").is_none());
        for app in [
            "GuGuai.exe",
            "UU.exe",
            "leigod.exe",
            "xunyou.exe",
            "ExitLag.exe",
            "Qiyou.exe",
        ] {
            assert!(provider(app).is_some());
        }
        assert!(game_title("steam.exe").is_none());
        assert!(game_title("r5apex.exe.old").is_none());
    }
    #[test]
    fn transport_port_and_owner_are_all_required() {
        let mut provider = Accelerator {
            name: "古怪".into(),
            launcher: String::new(),
            app: r"D:\Tools\GuGuai.exe".into(),
            running: true,
            games: vec![Game {
                app: "r5apex_dx12.exe".into(),
                name: "Apex".into(),
                ports: vec![Relay {
                    network: "udp",
                    port: 3210,
                    active: false,
                }],
                ..Default::default()
            }],
            ambiguous: false,
        };
        let data = json!({"connections":[
            {"id":"valid","metadata":{"network":"UDP","sourcePort":57302,"destinationPort":"3210","process":"GuGuai.exe","destinationIP":"do-not-share"}},
            {"id":"protocol","metadata":{"network":"tcp","destinationPort":"3210","process":"GuGuai.exe"}},
            {"id":"owner","metadata":{"network":"udp","destinationPort":"3210","process":"browser.exe"}},
            {"id":"path","metadata":{"network":"udp","destinationPort":"3210","processPath":"E:\\Other\\GuGuai.exe"}},
            {"id":"control","metadata":{"network":"udp","destinationPort":"443","process":"GuGuai.exe"}},
            {"id":"invalid","metadata":{"network":"udp","destinationPort":"65536","sourcePort":0,"process":"GuGuai.exe"}},
            {"id":"game","metadata":{"network":"tcp","destinationPort":"443","processPath":"D:\\Games\\r5apex_dx12.exe"}}
        ]});
        let mut conns = crate::discovery::connections(&data);
        assign(
            std::slice::from_mut(&mut provider),
            &mut conns,
            &mut Claims::default(),
        );
        assert_eq!(conns[0]["app"], "GuGuai.exe");
        assert_eq!(conns[0]["gameApp"], r"D:\Games\r5apex_dx12.exe");
        assert_eq!(conns[0]["sourcePort"], 57302);
        assert_eq!(conns[0]["destinationPort"], 3210);
        assert!(provider.games[0].ports[0].active);
        assert!(conns[1..].iter().all(|c| c["gameApp"].is_null()));
        assert!(conns[5]["destinationPort"].is_null() && conns[5]["sourcePort"].is_null());
        assert!(!serde_json::to_string(&conns)
            .unwrap()
            .contains("do-not-share"));
        let mut conns = crate::discovery::connections(&data);
        provider.ambiguous = true;
        assign(
            std::slice::from_mut(&mut provider),
            &mut conns,
            &mut Claims::default(),
        );
        assert!(conns.iter().all(|c| c["gameApp"].is_null()));
    }
}
