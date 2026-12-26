import {
  appMatch,
  appRule,
  base,
  eq,
  fresh,
  type Accelerator,
  type AppInfo,
  type Connection,
  type GameSession,
  type LibraryGame,
  type State,
  type Rule,
} from "./types";

// Elevated games may be missing from the ordinary app list. Enrich the
// existing entry when possible. Never collapse two distinct installations.
export function detectedApps(
  apps: AppInfo[],
  devices: Accelerator[] = [],
  library: LibraryGame[] = [],
): AppInfo[] {
  if (!devices.length && !library.length) return apps;
  const items = [...apps];
  function add(
    path: string,
    name: string,
    running: boolean,
    online: boolean,
    installed = false,
  ) {
    const candidates = items.filter((a) => appMatch(path, a.path));
    const item =
      items.find((a) => eq(a.path, path)) ||
      (candidates.length === 1 ? candidates[0] : undefined);
    if (item)
      items[items.indexOf(item)] = {
        ...item,
        name,
        running: item.running || running,
        installed: item.installed || installed,
        online: item.online || online,
      };
    else items.unshift({ path, name, running, online, installed });
  }
  for (const game of library)
    add(game.app, game.name, game.running, false, game.source !== "运行进程");
  for (const d of devices) {
    add(
      d.app,
      d.name,
      d.running,
      d.games.length > 0,
      !!d.launcher || !d.running,
    );
    for (const g of d.games) add(g.app, g.name, true, true);
  }
  return items;
}
export function portText(c: Connection) {
  return c.network && c.destinationPort
    ? c.network.toUpperCase() +
        " " +
        (c.sourcePort ? c.sourcePort + " → " : "") +
        c.destinationPort
    : "";
}
export function connectionText(c: Connection) {
  return [
    c.app,
    c.gameApp,
    c.relayApp,
    c.gameName,
    c.accelerator,
    c.chain?.join(" "),
    portText(c),
  ]
    .join(" ")
    .toLowerCase();
}
export function gameText(d: Accelerator, g?: GameSession) {
  return [
    d.name,
    d.app,
    g?.name,
    g?.app,
    ...(g?.links || []).flatMap((l) => [
      l.network,
      l.gamePort,
      l.acceleratorPort,
    ]),
    ...(g?.ports || []).flatMap((p) => [p.network, p.port]),
  ]
    .join(" ")
    .toLowerCase();
}
export function sameApp(a: string, b: string) {
  return (
    !!a &&
    !!b &&
    (eq(a, b) || ((base(a) === a || base(b) === b) && eq(base(a), base(b))))
  );
}
export function gameTraffic(
  conns: Connection[],
  d: Accelerator,
  g: GameSession,
) {
  const seen = new Set<string>();
  const peers = d.games.filter((item) => sameApp(item.app, g.app));
  return conns.filter((c) => {
    if (
      c.bypass ||
      !c.gameApp ||
      !sameApp(c.gameApp, g.app) ||
      !sameApp(c.relayApp || c.app, d.app) ||
      (c.id && seen.has(c.id))
    )
      return false;
    if (c.gameInstance || g.instance) {
      if (c.gameInstance !== g.instance) return false;
    } else if (peers.length > 1) {
      // Old worker snapshots lack instance IDs. Only a unique local relay
      // pair can distinguish two launches of the same executable.
      const owns = (item: GameSession) =>
        item.links?.some(
          (link) =>
            link.network === c.network &&
            link.gamePort === c.sourcePort &&
            link.acceleratorPort === c.destinationPort,
        );
      if (!c.relayApp || !owns(g) || peers.filter(owns).length !== 1)
        return false;
    }
    if (c.id) seen.add(c.id);
    return true;
  });
}

export const clientPath = (p: Accelerator) => p.launcher || p.app;

export function choices(devices: Accelerator[]) {
  const clients = new Map<string, Accelerator>();
  for (const item of devices) {
    const id = clientPath(item).toLowerCase();
    const prev = clients.get(id);
    if (!prev) clients.set(id, item);
    else {
      clients.set(id, {
        ...prev,
        running: prev.running || item.running,
        games: [...prev.games, ...item.games],
        ambiguous: prev.ambiguous || item.ambiguous,
      });
    }
  }
  return [...clients.values()].sort(
    (a, b) =>
      Number(b.running) - Number(a.running) ||
      a.name.localeCompare(b.name, "zh-CN"),
  );
}
export function gameLibrary(
  state: Pick<State, "gameLibrary" | "accelerators" | "policy">,
) {
  const games = [...(state.gameLibrary || [])];
  for (const d of state.accelerators || [])
    for (const g of d.games) {
      const known = games.find((item) => sameApp(item.app, g.app));
      const item = {
        app: g.app,
        name: g.name,
        running: true,
        source: known?.source || "运行进程",
      };
      if (!known) games.push(item);
      else
        games[games.indexOf(known)] = {
          ...item,
          app: base(g.app) === g.app ? known.app : g.app,
        };
    }
  for (const r of state.policy.rules) {
    if (
      !r.domain &&
      (r.gameMode || r.gamePorts) &&
      !games.some((g) => sameApp(r.app, g.app))
    ) {
      games.push({
        name: base(r.app).replace(/\.exe$/i, ""),
        app: r.app,
        source: "已设置",
        running: false,
      });
    }
  }
  return games.sort(
    (a, b) =>
      Number(b.running) - Number(a.running) ||
      a.name.localeCompare(b.name, "zh-CN"),
  );
}

export function gameChoice(
  game: LibraryGame,
  clients: Accelerator[],
  preferred = "",
) {
  const live = clients.filter(
    (d) => d.running && d.games.some((g) => sameApp(g.app, game.app)),
  );
  const running = clients.filter((d) => d.running);
  // Never replace an absent explicit choice with another provider.
  const automatic =
    live.length === 1
      ? live[0]
      : live.length === 0 && running.length === 1
        ? running[0]
        : clients.length === 1
          ? clients[0]
          : undefined;
  const selected = preferred
    ? clients.find((d) => eq(clientPath(d), preferred))
    : automatic;
  return { selected, live, automatic };
}
export function gamePlan(
  game: LibraryGame,
  rules: Rule[],
  mode: "direct" | "accelerate",
  pin: string,
) {
  const current = appRule(rules, game.app);
  const exact =
    current && eq(current.app, game.app)
      ? current
      : rules.find((r) => !r.domain && eq(r.app, game.app));
  return {
    ...(exact || fresh("", game.app)),
    app: game.app,
    action: "direct" as const,
    disabled: false,
    target: "",
    backup: "",
    gameMode: mode,
    accelerator: pin,
    gamePorts: mode === "accelerate",
  };
}
