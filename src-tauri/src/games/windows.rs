use super::{agrees, game_title, gu_guai, provider, same_process, Accelerator, Game, Link, Relay};
use super::{
    library::{client_name, Library},
    products::ProductCache,
    LibraryGame, Report,
};
use crate::{rules::basename, sockets::Snapshot};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    net::SocketAddr,
    time::{Duration, Instant},
};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[derive(Default)]
pub(super) struct Scanner {
    library: Library,
    products: ProductCache,
    refreshed: Option<Instant>,
    claims: super::LiveClaims,
}
#[derive(Debug)]
struct Process {
    pid: u32,
    parent: Option<u32>,
    observed_path: bool,
    app: String,
    started: u64,
    name: String,
}

impl Process {
    fn session_key(&self, games: &[Self]) -> String {
        let root = self.instance(games);
        let started = games
            .iter()
            .find(|g| g.pid == root)
            .map_or(self.started, |g| g.started);
        format!("{root}-{started}")
    }

    // Some games start a second, protected copy of their executable. The
    // launcher may own the local sockets while its child owns the UDP traffic.
    // Require a live parent chain, a unique installation and a known root path.
    // Independent launches (even from the same directory) stay separate.
    fn instance(&self, games: &[Self]) -> u32 {
        if !std::path::Path::new(&self.app).is_absolute() {
            return self.pid;
        }
        let mut root = self;
        for _ in 0..16 {
            let Some(parent) = games.iter().find(|p| {
                Some(p.pid) == root.parent
                    && p.app.eq_ignore_ascii_case(&root.app)
                    && (root.started == 0 || p.started <= root.started)
            }) else {
                return if root.observed_path {
                    root.pid
                } else {
                    self.pid
                };
            };
            root = parent;
        }
        self.pid
    }
}

fn alive(library: &Library, products: &mut ProductCache) -> (Vec<Process>, Vec<Process>) {
    products.begin();
    let known = library.by_name();
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    let mut boosters = Vec::new();
    let mut games = Vec::new();
    for (pid, p) in sys.processes() {
        let app = p
            .exe()
            .and_then(|f| f.to_str())
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| p.name().to_string_lossy().into_owned());
        // Isolated integration workers must never see the user's own games.
        #[cfg(debug_assertions)]
        if let Some(root) = std::env::var_os("WINARTER_TEST_ROOT") {
            if !std::path::Path::new(&app).starts_with(&root) {
                continue;
            }
        }
        let observed_path = std::path::Path::new(&app).is_absolute();
        let registered = library.client(&app);
        let exe = basename(&app);
        let by_image = known.get(&exe.to_lowercase());
        // Regional editions can share a filename. Without a full path there
        // is no safe way to assign a live session to either installation.
        if matches!(by_image, Some(None)) && exe == app {
            continue;
        }
        let game = by_image.and_then(|entry| match entry {
            Some(g) => same_process(&g.app, &app).then_some(*g),
            None => library
                .games
                .iter()
                .find(|g| app.eq_ignore_ascii_case(&g.app)),
        });
        let (list, name, full) = if let Some((path, title)) = registered {
            (&mut boosters, title.clone(), path.clone())
        } else if let Some(title) = provider(&app) {
            (&mut boosters, title.to_owned(), app)
        } else if let Some(installed) = game {
            (&mut games, installed.name.clone(), installed.app.clone())
        } else if let Some(title) = game_title(&app) {
            (&mut games, title.into(), app)
        } else if let Some(title) = super::stores::shipping_title(&app) {
            (&mut games, title, app)
        } else if let Some((_, title)) = library.engine(&app) {
            (&mut boosters, title.clone(), app)
        } else if let Some(title) = client_name(
            &app,
            std::path::Path::new(exe)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(""),
        )
        .or_else(|| products.detect(&app))
        {
            // Unregistered, portable clients can still own a verified relay.
            // Discovery alone does not grant permission to launch their EXE.
            (&mut boosters, title, app)
        } else {
            continue;
        };
        list.push(Process {
            pid: pid.as_u32(),
            parent: p.parent().map(|pid| pid.as_u32()),
            observed_path,
            app: full,
            started: p.start_time(),
            name,
        });
    }
    boosters.sort_by_key(|p| p.pid);
    games.sort_by_key(|p| p.pid);
    (boosters, games)
}

fn points_to(endpoint: SocketAddr, dst: SocketAddr) -> bool {
    endpoint.port() == dst.port()
        && (endpoint.ip() == dst.ip()
            || (endpoint.ip().is_unspecified() && endpoint.is_ipv4() == dst.is_ipv4()))
}

// The UDP table has no remote endpoints. Index unambiguous owners for
// 127.0.0.1 / ::1 and wildcard bindings, then require a *live* controller
// connection with both ports and the game executable to establish a pair.
#[derive(Clone, Debug, Default)]
pub(super) struct DatagramOwners {
    game: HashMap<(u64, u16), (String, String, String)>,
    accelerator: HashMap<(u64, u16), usize>,
}
impl DatagramOwners {
    fn capture(snapshot: &Snapshot, games: &[Process], boosters: &[Process]) -> Self {
        let mut owners = HashMap::new();
        for &(pid, addr) in &snapshot.udp {
            let ip = addr.ip();
            if !ip.is_unspecified()
                && !matches!(ip, std::net::IpAddr::V4(i) if i == std::net::Ipv4Addr::LOCALHOST)
                && !matches!(ip, std::net::IpAddr::V6(i) if i == std::net::Ipv6Addr::LOCALHOST)
            {
                continue;
            }
            owners
                .entry((if ip.is_ipv4() { 4 } else { 6 }, addr.port()))
                .and_modify(|old| {
                    if *old != Some(pid) {
                        *old = None
                    }
                })
                .or_insert(Some(pid));
        }
        let mut known = Self::default();
        for (key, owner) in owners {
            let Some(pid) = owner else { continue };
            if let Some(g) = games.iter().find(|g| g.pid == pid) {
                known
                    .game
                    .insert(key, (g.app.clone(), g.name.clone(), g.session_key(games)));
            } else if let Some(index) = boosters.iter().position(|b| b.pid == pid) {
                known.accelerator.insert(key, index);
            }
        }
        known
    }
    pub(super) fn attach(
        &self,
        devices: &mut [Accelerator],
        conns: &[serde_json::Value],
        claims: &super::Claims,
    ) {
        if self.game.is_empty() || self.accelerator.is_empty() {
            return;
        }
        for c in conns {
            if c["network"] != "udp" {
                continue;
            }
            let (Some(family), Some(src), Some(dst), Some(app)) = (
                c["loopback"].as_u64(),
                super::port(&c["sourcePort"]),
                super::port(&c["destinationPort"]),
                c["app"].as_str(),
            ) else {
                continue;
            };
            let Some((path, name, instance)) = self.game.get(&(family, src)) else {
                continue;
            };
            if !same_process(path, app) || !super::belongs_to(claims, c, instance) {
                continue;
            }
            let Some(device) = self
                .accelerator
                .get(&(family, dst))
                .and_then(|i| devices.get_mut(*i))
            else {
                continue;
            };
            let index = device
                .games
                .iter()
                .position(|g| g.instance == *instance && same_process(&g.app, path))
                .unwrap_or_else(|| {
                    device.games.push(Game {
                        name: name.clone(),
                        app: path.clone(),
                        instance: instance.clone(),
                        ..Default::default()
                    });
                    device.games.len() - 1
                });
            let link = Link {
                network: "udp",
                family,
                game_port: src,
                accelerator_port: dst,
            };
            let links = &mut device.games[index].links;
            if links.len() < 64 && !links.contains(&link) {
                links.push(link);
            }
            if device.games.len() > 1 {
                device.ambiguous = true;
                for game in &mut device.games {
                    game.ports.clear()
                }
            }
        }
    }
}

fn relay_clients(s: &Snapshot, booster: &Process, games: &[Process]) -> Vec<Game> {
    let reverse: HashSet<_> = s
        .tcp
        .iter()
        .filter(|row| row.pid == booster.pid)
        .filter_map(|row| row.peer.map(|peer| (row.local, peer)))
        .collect();
    let mut found = BTreeMap::<u32, (&Process, BTreeSet<Link>)>::new();
    for g in games {
        let instance = g.instance(games);
        for t in s.tcp.iter().filter(|r| r.pid == g.pid) {
            let Some(peer) = t.peer else { continue };
            // Match both ends, including IP family and the game-side port.
            // The accelerator has to be the listener, not a random client.
            if !reverse.contains(&(peer, t.local))
                || !s
                    .tcp
                    .iter()
                    .any(|r| r.pid == booster.pid && r.peer.is_none() && points_to(r.local, peer))
            {
                continue;
            }
            found
                .entry(instance)
                .or_insert_with(|| (g, BTreeSet::new()))
                .1
                .insert(Link {
                    network: "tcp",
                    family: if peer.is_ipv4() { 4 } else { 6 },
                    game_port: t.local.port(),
                    accelerator_port: peer.port(),
                });
        }
    }
    found
        .into_values()
        .map(|(g, links)| Game {
            name: g.name.clone(),
            app: g.app.clone(),
            instance: g.session_key(games),
            links: links.into_iter().take(64).collect(),
            ..Default::default()
        })
        .collect()
}

fn associate(
    booster: &Process,
    s: &Snapshot,
    games: &[Process],
    session: Option<gu_guai::Session>,
    multiple: bool,
) -> Accelerator {
    let mut result = Accelerator {
        app: booster.app.clone(),
        name: booster.name.clone(),
        running: true,
        games: relay_clients(s, booster, games),
        ..Default::default()
    };
    result.ambiguous = multiple || result.games.len() > 1;
    if result.ambiguous {
        return result;
    }
    let Some(session) = session else {
        return result;
    };
    let mut matches = games.iter().filter(|g| {
        agrees(&g.app, &session.title) || g.name.to_lowercase().replace(' ', "") == session.title
    });
    let Some(game) = matches.next() else {
        return result;
    };
    let instance = game.instance(games);
    if matches.any(|g| g.instance(games) != instance)
        || result
            .games
            .first()
            .is_some_and(|g| !same_process(&g.app, &game.app))
    {
        result.ambiguous = true;
        return result;
    }
    let active_tcp = session.tcp.is_some_and(|port| {
        s.tcp.iter().any(|t| {
            t.pid == booster.pid
                && t.peer.is_some_and(|p| {
                    p.port() == port && !p.ip().is_loopback() && p.ip() != t.local.ip()
                })
        })
    });
    let has_udp = s.udp.iter().any(|(pid, addr)| {
        !addr.ip().is_loopback()
            && games
                .iter()
                .any(|g| g.pid == *pid && g.instance(games) == instance)
    }) && s
        .udp
        .iter()
        .any(|(pid, addr)| *pid == booster.pid && !addr.ip().is_loopback());
    // A port choice in acc_config.json is only a candidate. Confirm it
    // against a live local pair or an active node connection plus game I/O.
    if result.games.is_empty() {
        if !active_tcp || !has_udp {
            return result;
        }
        result.games.push(Game {
            name: game.name.clone(),
            app: game.app.clone(),
            instance: game.session_key(games),
            ..Default::default()
        });
    }
    let matched = &mut result.games[0];
    if let Some(port) = session.tcp {
        matched.ports.push(Relay {
            network: "tcp",
            port,
            active: active_tcp,
        });
    }
    if let Some(port) = session.udp {
        // Windows UDP endpoint tables have no remote peer. Only a matching
        // connection from the controller can mark this destination as live.
        matched.ports.push(Relay {
            network: "udp",
            port,
            active: false,
        });
    }
    result
}

impl Scanner {
    pub fn scan(&mut self) -> Report {
        if super::library::rescan_requested()
            || self
                .refreshed
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(90))
        {
            self.library = Library::scan();
            self.refreshed = Some(Instant::now());
        }
        let (boosters, games) = alive(&self.library, &mut self.products);
        let s = if !boosters.is_empty() && !games.is_empty() {
            Snapshot::read(true)
        } else {
            Snapshot::default()
        };
        let mut counts = HashMap::new();
        for b in &boosters {
            *counts.entry(basename(&b.app).to_lowercase()).or_insert(0) += 1
        }
        let mut reports = Vec::new();
        for b in &boosters {
            let exe = basename(&b.app).to_lowercase();
            let session = if exe == "guguai.exe" && !games.is_empty() && counts[&exe] == 1 {
                gu_guai::current(&b.app, b.started)
            } else {
                None
            };
            let mut d = associate(b, &s, &games, session, counts[&exe] > 1);
            // A product name identifies a family, not its installation.
            if let Some(path) = self.library.launcher(&b.app) {
                d.launcher = path.to_owned();
            }
            reports.push(d);
        }
        for (path, name) in &self.library.clients {
            if reports.iter().all(|p| {
                !p.app.eq_ignore_ascii_case(path) && !path.eq_ignore_ascii_case(&p.launcher)
            }) {
                reports.push(Accelerator {
                    name: name.clone(),
                    app: path.clone(),
                    launcher: path.clone(),
                    ..Default::default()
                });
            }
        }
        let mut library = self.library.games.clone();
        for game in &games {
            if let Some(known) = library
                .iter_mut()
                .find(|g| g.app.eq_ignore_ascii_case(&game.app))
            {
                known.running = true;
            } else {
                library.push(LibraryGame {
                    name: game.name.clone(),
                    app: game.app.clone(),
                    source: "运行进程".into(),
                    running: true,
                });
            }
        }
        library.sort_by_key(|g| (!g.running, g.name.to_lowercase()));
        library.dedup_by(|a, b| a.app.eq_ignore_ascii_case(&b.app));
        Report {
            accelerators: reports,
            games: library,
            unresolved: self.library.unresolved.clone(),
            claims: self.claims.clone(),
            udp: DatagramOwners::capture(&s, &games, &boosters),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sockets::Tcp;
    fn process(pid: u32, name: &str) -> Process {
        Process {
            pid,
            parent: None,
            observed_path: std::path::Path::new(name).is_absolute(),
            app: name.into(),
            name: provider(name)
                .or_else(|| game_title(name))
                .unwrap_or(name)
                .to_owned(),
            started: 1,
        }
    }
    fn session() -> Option<gu_guai::Session> {
        Some(gu_guai::Session {
            title: "apex英雄".into(),
            tcp: Some(3210),
            udp: Some(4321),
        })
    }
    fn pair(s: &mut Snapshot, pid: u32, game_port: u16, booster_port: u16) {
        let local = SocketAddr::from(([127, 0, 0, 1], game_port));
        let peer = SocketAddr::from(([127, 0, 0, 1], booster_port));
        s.tcp.extend([
            Tcp {
                pid,
                local,
                peer: Some(peer),
            },
            Tcp {
                pid: 1,
                local: peer,
                peer: Some(local),
            },
            Tcp {
                pid: 1,
                local: peer,
                peer: None,
            },
        ]);
    }
    #[test]
    fn requires_two_live_owners_listener_and_exact_reverse_tuple() {
        let b = process(1, "GuGuai.exe");
        let games = [process(2, "r5apex_dx12.exe")];
        let mut s = Snapshot::default();
        assert!(associate(&b, &s, &games, session(), false).games.is_empty());
        pair(&mut s, 2, 16384, 46210);
        let result = associate(&b, &s, &games, session(), false);
        assert_eq!(result.games[0].links[0].accelerator_port, 46210);
        assert_eq!(result.games[0].links[0].game_port, 16384);
        assert_eq!(result.games[0].ports.len(), 2);
        assert!(!result.games[0].ports[1].active);
        assert!(associate(&b, &s, &games, None, false).games[0]
            .ports
            .is_empty());
        s.tcp[1].local.set_ip("127.0.0.2".parse().unwrap());
        assert!(associate(&b, &s, &games, session(), false).games.is_empty());
        s.tcp[1].local.set_ip("127.0.0.1".parse().unwrap());
        s.tcp[1].pid = 99;
        assert!(associate(&b, &s, &games, session(), false).games.is_empty());
        s.tcp[1].pid = 1;
        s.tcp.pop();
        assert!(associate(&b, &s, &games, session(), false).games.is_empty());
    }
    #[test]
    fn pubg_child_and_parent_share_a_session_only_for_one_verified_installation() {
        let b = process(1, "GuGuai.exe");
        let path = r"D:\Games\PUBG\TslGame.exe";
        let mut games = [process(2, path), process(3, path)];
        games[1].parent = Some(2);
        games[1].observed_path = false;
        games[1].started = 4;
        let current = || {
            Some(gu_guai::Session {
                title: "pubg".into(),
                tcp: Some(3210),
                udp: Some(4321),
            })
        };
        let mut s = Snapshot::default();
        pair(&mut s, 2, 16566, 44002);
        let linked = associate(&b, &s, &games, current(), false);
        assert!(!linked.ambiguous);
        assert_eq!(linked.games[0].ports.len(), 2);
        pair(&mut s, 3, 16567, 44002);
        games.reverse();
        let split = associate(&b, &s, &games, current(), false);
        assert!(!split.ambiguous);
        assert_eq!(split.games.len(), 1);
        assert_eq!(split.games[0].links.len(), 2);
        assert_eq!(split.games[0].ports.len(), 2);
        // A second independent instance or regional edition must never
        // receive a node port based solely on a shared executable name.
        games[0].parent = None;
        let independent = associate(&b, &s, &games, current(), false);
        assert!(independent.ambiguous);
        assert!(independent.games.iter().all(|g| g.ports.is_empty()));
        games[0].parent = Some(2);
        games[1].started = 5;
        assert!(associate(&b, &s, &games, current(), false).ambiguous);
        games[1].started = 1;
        games[1].observed_path = false;
        assert!(associate(&b, &s, &games, current(), false).ambiguous);
        games[1].observed_path = true;
        games[0].app = r"D:\Other\TslGame.exe".into();
        assert!(associate(&b, &s, &games, current(), false).ambiguous);
    }
    #[test]
    fn game_io_from_a_verified_child_counts_without_a_tcp_loopback() {
        let b = process(1, "GuGuai.exe");
        let path = r"C:\Games\Apex\r5apex.exe";
        let mut games = [process(2, path), process(3, path)];
        games[1].parent = Some(2);
        let mut s = Snapshot::default();
        s.tcp.push(Tcp {
            pid: 1,
            local: "10.0.0.1:16990".parse().unwrap(),
            peer: Some("192.0.2.4:3210".parse().unwrap()),
        });
        s.udp.extend([
            (1, "0.0.0.0:50001".parse().unwrap()),
            (3, "0.0.0.0:50003".parse().unwrap()),
        ]);
        let result = associate(&b, &s, &games, session(), false);
        assert!(!result.ambiguous);
        assert_eq!(result.games[0].ports.len(), 2);
        games[1].parent = None;
        let independent = associate(&b, &s, &games, session(), false);
        assert!(independent.ambiguous && independent.games.is_empty());
        games[1].parent = Some(2);
        games[1].app = r"D:\Games\Unrelated.exe".into();
        games[1].name = "Unrelated".into();
        assert!(associate(&b, &s, &games, session(), false).games.is_empty());
    }
    #[test]
    fn simultaneous_games_keep_distinct_local_ports_and_never_share_node_traffic() {
        let b = process(1, "GuGuai.exe");
        let games = [process(2, "r5apex.exe"), process(3, "cs2.exe")];
        let mut s = Snapshot::default();
        pair(&mut s, 2, 16234, 49113);
        pair(&mut s, 3, 16235, 49113);
        let result = associate(&b, &s, &games, session(), false);
        assert!(result.ambiguous);
        assert_eq!(result.games.len(), 2);
        assert!(result.games.iter().all(|g| g.ports.is_empty()));
        assert_eq!(result.games[0].links[0].game_port, 16234);
        assert_eq!(result.games[1].links[0].game_port, 16235);
        let mismatch = associate(&b, &s, &games[1..], session(), false);
        assert!(mismatch.games[0].ports.is_empty());
        assert!(associate(&b, &s, &games[..1], session(), true).games[0]
            .ports
            .is_empty());
    }
    #[test]
    fn udp_uses_the_same_instance_as_tcp_and_never_transfers_stale_ports() {
        let path = r"C:\Games\Pubg\TslGame.exe";
        let mut games = [process(2, path), process(3, path)];
        let boosters = [process(1, "UUEngine.exe")];
        let mut snapshot = Snapshot::default();
        pair(&mut snapshot, 2, 46002, 47001);
        snapshot.udp.extend([
            (2, "0.0.0.0:46002".parse().unwrap()),
            (3, "0.0.0.0:46003".parse().unwrap()),
            (1, "127.0.0.1:47001".parse().unwrap()),
        ]);
        let claims = super::super::LiveClaims::default();
        let sample = |games: &[Process]| Report {
            accelerators: vec![associate(&boosters[0], &snapshot, games, None, false)],
            udp: DatagramOwners::capture(&snapshot, games, &boosters),
            claims: claims.clone(),
            ..Default::default()
        };
        let flow = |id: &str, network: &str, port: u16| {
            serde_json::json!({
                "id":id, "app":path, "network":network, "loopback":4,
                "sourcePort":port, "destinationPort":47001
            })
        };
        let input = [
            flow("tcp", "tcp", 46002),
            flow("one", "udp", 46002),
            flow("two", "udp", 46003),
        ];
        let mut conns = input.clone();
        let split = sample(&games).devices(&mut conns);
        assert_eq!(split[0].games.len(), 2);
        assert!(split[0].ambiguous);
        assert_eq!(split[0].games[0].links.len(), 2);
        assert_eq!(split[0].games[1].links.len(), 1);
        assert_eq!(conns[0]["gameInstance"], "2-1");
        assert_eq!(conns[1]["gameInstance"], "2-1");
        assert_eq!(conns[2]["gameInstance"], "3-1");

        // Same PID, path and ports after a restart. Keep the old connection
        // unassigned until the controller reports a fresh connection ID.
        games[1].started = 7;
        let mut stale = input.clone();
        let after_restart = sample(&games).devices(&mut stale);
        assert_eq!(after_restart[0].games.len(), 1);
        assert!(stale[2]["gameInstance"].is_null());
        let mut fresh = input.clone();
        fresh[2]["id"] = serde_json::json!("fresh");
        sample(&games).devices(&mut fresh);
        assert_eq!(fresh[2]["gameInstance"], "3-7");

        // A verified child belongs to the same launch as its parent.
        games[1].parent = Some(2);
        let mut child = input;
        child[2]["id"] = serde_json::json!("child");
        let combined = sample(&games).devices(&mut child);
        assert_eq!(combined[0].games.len(), 1);
        assert!(!combined[0].ambiguous);
        assert_eq!(combined[0].games[0].links.len(), 3);
        assert_eq!(child[2]["gameInstance"], "2-1");
    }

    #[test]
    fn maps_verified_tcp_and_udp_to_non_default_clients_only() {
        let clients = [process(1, "UUEngine.exe"), process(4, "Qiyou.exe")];
        let games = [process(2, "cs2.exe"), process(3, "TslGame.exe")];
        let mut s = Snapshot::default();
        pair(&mut s, 2, 56001, 43001);
        s.udp.extend([
            (3, "0.0.0.0:56002".parse().unwrap()),
            (4, "127.0.0.1:43002".parse().unwrap()),
            (2, "[::]:56001".parse().unwrap()),
            (4, "[::1]:43002".parse().unwrap()),
        ]);
        let report = |s: &Snapshot| Report {
            accelerators: clients
                .iter()
                .map(|b| associate(b, s, &games, None, false))
                .collect(),
            udp: DatagramOwners::capture(s, &games, &clients),
            ..Default::default()
        };
        let raw = serde_json::json!({"connections":[
            {"metadata":{"network":"TCP","sourceIP":"127.0.0.1","destinationIP":"127.0.0.1","sourcePort":56001,"destinationPort":43001,"process":"cs2.exe"}},
            {"metadata":{"network":"udp","sourceIP":"127.0.0.1","destinationIP":"127.0.0.1","sourcePort":56002,"destinationPort":"43002","process":"TslGame.exe"}},
            {"metadata":{"network":"udp","sourceIP":"127.0.0.1","destinationIP":"127.0.0.1","sourcePort":56002,"destinationPort":"43002","process":"browser.exe"}},
            {"metadata":{"network":"udp","sourceIP":"127.0.0.1","destinationIP":"192.0.2.3","sourcePort":56002,"destinationPort":"43002","process":"TslGame.exe"}},
            {"metadata":{"network":"udp","sourceIP":"::1","destinationIP":"::1","sourcePort":56001,"destinationPort":"43002","process":"cs2.exe"}},
            {"metadata":{"network":"udp","sourceIP":"127.0.0.1","destinationIP":"::1","sourcePort":56002,"destinationPort":"43002","process":"TslGame.exe"}}
        ]});
        let mut conns = crate::discovery::connections(&raw);
        let devices = report(&s).devices(&mut conns);
        assert_eq!(devices[0].name, "网易 UU");
        assert_eq!(devices[1].games.len(), 2);
        assert!(devices[1].ambiguous);
        assert_eq!(conns[0]["relayApp"], "UUEngine.exe");
        assert_eq!(conns[1]["accelerator"], "奇游加速器");
        assert_eq!(conns[1]["gameName"], "PUBG");
        assert_eq!(conns[4]["gameName"], "Counter-Strike 2");
        for i in [2, 3, 5] {
            assert!(conns[i]["gameApp"].is_null());
        }
        assert!(devices
            .iter()
            .all(|d| d.games.iter().all(|g| g.ports.is_empty())));
        assert!(!serde_json::to_string(&report(&s))
            .unwrap()
            .contains("56002"));
        s.udp.push((1234, "0.0.0.0:43002".parse().unwrap()));
        let mut conns = crate::discovery::connections(&raw);
        let devices = report(&s).devices(&mut conns);
        assert!(conns[1]["gameApp"].is_null());
        assert_eq!(devices[1].games.len(), 1);
        assert_eq!(devices[1].games[0].app, "cs2.exe");
    }
    #[test]
    fn active_node_without_local_handoff_needs_game_io_and_session_proof() {
        let b = process(1, "GuGuai.exe");
        let games = [process(2, "r5apex.exe")];
        let mut s = Snapshot::default();
        s.tcp.push(Tcp {
            pid: 1,
            local: SocketAddr::from(([10, 1, 2, 3], 16400)),
            peer: Some(SocketAddr::from(([192, 0, 2, 14], 3210))),
        });
        assert!(associate(&b, &s, &games, session(), false).games.is_empty());
        for id in [1, 2] {
            s.udp
                .push((id, SocketAddr::from(([0, 0, 0, 0], 50000 + id as u16))))
        }
        let r = associate(&b, &s, &games, session(), false);
        assert!(r.games[0].ports[0].active && !r.games[0].ports[1].active);
        assert!(associate(&b, &s, &games, None, false).games.is_empty());
        s.tcp[0].peer.as_mut().unwrap().set_port(443);
        assert!(associate(&b, &s, &games, session(), false).games.is_empty());
    }
}
