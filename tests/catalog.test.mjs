import { test } from "node:test";
import assert from "node:assert/strict";
import { buildSync } from "esbuild";
const bundle = buildSync({
  stdin: {
    contents:
      'export * from "./src/catalog"; export * from "./src/sites"; export * from "./src/types"; export * from "./src/gameFlows"; export * from "./src/edge";',
    resolveDir: process.cwd(),
  },
  bundle: true,
  format: "esm",
  write: false,
}).outputFiles[0].text;
const {
  edgeGroups,
  edgeUpdateText,
  edgeOverride,
  appRule,
  appDraft,
  hostMatch,
  siteRoot,
  siteName,
  siteSuggestion,
  siteResults,
  websiteRows,
  applicationRows,
  groupRows,
  parentRule,
  ruleDirection,
  missingPaths,
  gameTraffic,
  choices,
  clientPath,
  gamePlan,
  gameChoice,
  gameLibrary,
  detectedApps,
  connectionText,
  gameText,
  portText,
  fresh,
  blank,
} = await import(
  "data:text/javascript;base64," + Buffer.from(bundle).toString("base64")
);
function db(rules = [], extra = {}) {
  return { ...blank, policy: { ...blank.policy, rules }, ...extra };
}
const flow = (id, host, app, chain = ["DIRECT"]) => ({ id, host, app, chain });
const group = (rows) => groupRows(rows, true);
test("Edge version labels only confirm a current desktop, manifest and worker", () => {
  const target = "0.1.13";
  const ok = {
    expected: target,
    profiles: 1,
    confirmed: 1,
    verified: true,
    versions: [target],
    workers: [target],
  };
  assert.match(edgeUpdateText(ok, target), /已核验 1\/1/);
  assert.match(edgeUpdateText(undefined, target), /等待/);
  for (const change of [
    { profiles: 0, confirmed: 0 },
    { expected: "0.1.12" },
    { workers: ["0.1.12"] },
    { versions: ["0.1.12", target] },
    { profiles: 2 },
    { verified: false },
  ]) {
    assert.doesNotMatch(edgeUpdateText({ ...ok, ...change }, target), /已核验/);
  }
});
test("an app row owns only its path and never mutates its shared name rule", () => {
  const apps = ["C:/Old/Player.exe", "D:/New/Player.exe"].map((path) => ({
    path,
    name: "Player",
    installed: true,
  }));
  const common = { ...fresh("", "Player.exe"), action: "direct" };
  const rows = (rules) =>
    applicationRows(db(rules, { platform: "windows" }), apps, 3, "");
  const [first, second] = rows([common]);
  assert.equal(first.r, undefined);
  assert.equal(first.inherited, common);
  assert.equal(second.inherited, common);
  assert.deepEqual(missingPaths([first, second]), []);
  const edit = appDraft(first.app, first.r, first.inherited);
  assert.equal(edit.app, apps[0].path);
  assert.notEqual(edit.id, common.id);
  assert.equal(edit.action, "direct");
  const override = { ...edit, action: "proxy" };
  const [changed, other] = rows([override, common]);
  assert.equal(changed.r, override);
  assert.equal(changed.inherited, undefined);
  assert.equal(other.r, undefined);
  assert.equal(other.inherited, common);
  const disabled = { ...override, disabled: true };
  const [reverted] = rows([disabled, common]);
  assert.equal(reverted.r, disabled);
  assert.equal(reverted.inherited, common);
  assert.equal(appRule([disabled, common], first.app), common);
  assert.equal(rows([common, override])[0].inherited, common); // Manual shadow.
  assert.equal(rows([common])[0].inherited, common);
});
test("Linux case-distinct paths, names and observed traffic remain separate", () => {
  const apps = ["/opt/Demo/Foo", "/opt/Demo/foo"].map((path) => ({
    path,
    name: "Demo",
    installed: true,
  }));
  const [a, b] = apps;
  const direct = { ...fresh("", "Foo"), action: "direct" };
  const proxy = fresh("", b.path);
  const site = fresh("example.test", a.path);
  const state = db([direct, proxy, site], {
    platform: "linux",
    connections: [
      flow("1", "example.test", "Foo"),
      flow("2", "example.test", b.path, ["Proxy"]),
    ],
  });
  const rows = applicationRows(state, apps, 0, "");
  assert.equal(group(rows).length, 2);
  assert.deepEqual(
    rows.map((x) => x.list.map((c) => c.id)),
    [["1"], ["2"]],
  );
  assert.equal(rows[0].inherited, direct);
  assert.equal(rows[1].r, proxy);
  assert.equal(appRule([direct], b.path, "linux"), undefined);
  assert.equal(appRule([direct], b.path, "windows"), direct);
  assert.equal(appRule([proxy], a.path, "windows"), proxy);
  assert.equal(appRule([proxy], a.path, "linux"), undefined);
  state.connections[0].app = a.path;
  assert.deepEqual(
    websiteRows(state, 0, "")[0].list.map((x) => x.id),
    ["1"],
  );
});
test("new Edge overrides include children, existing exact exceptions stay exact", () => {
  const domain = "example.org",
    app = "C:/Edge/msedge.exe";
  const global = { ...fresh(domain), exact: true, action: "direct" };
  const item = { domain, app, ruleId: global.id };
  const quick = edgeOverride([global], item, "proxy");
  assert.equal(quick.exact, fresh(domain, app).exact);
  assert.notEqual(quick.id, global.id);
  assert.ok(hostMatch(quick, domain) && hostMatch(quick, "child." + domain));
  const own = { ...quick, exact: true };
  const saved = edgeOverride([own, global], item, "direct");
  assert.equal(saved.id, own.id);
  assert.equal(saved.exact, true);
  assert.equal(hostMatch(saved, "child." + domain), false);
});
test("Edge identifies tab sources, distinguishes actual routes and limits overrides to Edge", () => {
  const app = "C:/Program Files/Microsoft/Edge/Application/msedge.exe";
  const site = (domain, action, tab = false) => ({
    domain,
    app,
    tab,
    action,
    source: "automatic",
  });
  const state = db([], {
    edge: {
      exe: "msedge.exe",
      profiles: 1,
      granted: 1,
      sites: [
        site("api.github.com", "proxy"),
        site("github.com", "proxy", true),
        site("www.douyin.com", "direct"),
        site("a.github.io", "follow"),
        site("b.github.io", "follow"),
        site("notgithub.com", "follow"),
      ],
    },
    connections: [
      flow("1", "api.github.com", app, ["Proxy"]),
      flow("2", "github.com", "chrome.exe"),
      flow("3", "www.douyin.com", app),
      flow("4", "a.github.io", app, ["Relay"]),
    ],
  });
  const all = edgeGroups(state, "", "all", false, true);
  assert.equal(all.length, 5);
  assert.equal(all[0].members[0].domain, "github.com");
  assert.equal(all[0].members.length, 2);
  assert.equal(all[0].members[0].flows.length, 0);
  assert.equal(edgeGroups(state, "", "proxy", false, true).length, 2);
  assert.equal(edgeGroups(state, "", "direct", false, false).length, 1);
  assert.equal(edgeGroups(state, "", "all", true, false).length, 1);
  assert.equal(
    edgeGroups(state, "抖音", "all", false, true)[0].root,
    "douyin.com",
  );
  const exception = edgeOverride(
    state.policy.rules,
    all[0].members[1],
    "direct",
  );
  assert.equal(exception.domain, "api.github.com");
  assert.equal(exception.action, "direct");
  assert.equal(exception.app, app);
  assert.equal(state.policy.rules.length, 0);
});
test("directory creation estimates are opt-in and never replace an installer date", () => {
  const stamp = new Date(2024, 3, 16, 12).getTime();
  const apps = [
    "C:/Tools/App/Test.exe",
    "C:/Other/Second.exe",
    "C:/Windows/System32/Cmd.exe",
  ].map((path, i) => ({
    path,
    name: path.split("/").pop(),
    installed: true,
    installDate: i === 1 ? "2025-10-11" : undefined,
    directoryCreatedMs: stamp,
  }));
  const current = applicationRows(db(), apps, 4, "");
  assert.equal(current[0].installDate, undefined);
  const estimated = applicationRows(db(), apps, 4, "", true);
  assert.equal(estimated[0].installDate, "2024-04-16");
  assert.ok(estimated[0].estimated);
  assert.equal(estimated[1].installDate, "2025-10-11");
  assert.ok(!estimated[1].estimated);
  assert.equal(estimated[2].installDate, undefined);
});
test("registrable sites preserve private tenants, country suffixes and an unknown intranet", () => {
  for (const [input, expected] of [
    ["WWW.Store.Example.Co.UK.", "example.co.uk"],
    ["foo.org.cn", "foo.org.cn"],
    ["assets.one.github.io", "one.github.io"],
    ["www.two.github.io", "two.github.io"],
    ["docs.github.com", "github.com"],
    ["api.lab.intranet", "api.lab.intranet"],
    ["dev.service.test", "service.test"],
    ["localhost", "localhost"],
    ["co.uk", "co.uk"],
  ]) {
    assert.equal(siteRoot(input), expected);
  }
  assert.equal(siteName("docs.github.com"), "GitHub");
  assert.equal(siteName("github.com.example.org"), "example.org");
  assert.equal(siteSuggestion("哔哩哔哩").host, "bilibili.com");
  assert.equal(
    siteSuggestion("https://docs.github.com/help?secret").host,
    "github.com",
  );
  assert.deepEqual(
    siteResults(
      ["x.baidu.com", "www.baidu.com", "baidu.com", "other.net"],
      "百度",
    ),
    ["baidu.com"],
  );
  assert.deepEqual(
    siteResults(
      ["help.github.com", "github.com"],
      "https://help.github.com/q?z",
    ),
    ["help.github.com"],
  );
});
test("website grouping, search, inherited filters and first-match flow attribution retain exceptions", () => {
  const parent = fresh("github.com"),
    child = { ...fresh("docs.github.com"), exact: true, action: "direct" },
    specific = { ...fresh("docs.github.com", "special.exe"), action: "block" },
    off = { ...fresh("off.github.com"), action: "direct", disabled: true };
  const state = db([specific, child, off, parent], {
    tabs: [
      "docs.github.com",
      "api.github.com",
      "off.github.com",
      "a.docs.github.com",
      "other.org",
      "api.github.com",
    ],
    connections: [
      flow("1", "docs.github.com", "special.exe"),
      flow("2", "docs.github.com", "web.exe"),
      flow("3", "a.docs.github.com", "web.exe", ["Node"]),
      flow("4", "api.github.com", "web.exe", ["Node"]),
      flow("5", "other.org", "web.exe"),
    ],
  });
  const before = JSON.stringify(state);
  const w = websiteRows(state, 0, "GitHub");
  assert.equal(w.length, 4);
  assert.equal(group(w).length, 1);
  assert.equal(group(w)[0].name, "GitHub");
  assert.equal(groupRows(w, false).length, 4);
  assert.equal(w[0].domain, "github.com");
  const ids = (r) => w.find((x) => x.r === r).list.map((x) => x.id);
  assert.deepEqual(ids(parent), ["3", "4"]);
  assert.deepEqual(ids(child), ["2"]);
  assert.deepEqual(ids(specific), ["1"]);
  assert.deepEqual(ids(off), []);
  const tab = websiteRows(state, 1, "");
  assert.deepEqual(
    tab.map((x) => ruleDirection(x.inherited || x.r)),
    ["direct", "proxy", "proxy", "proxy", "unset"],
  );
  assert.equal(websiteRows(state, 1, "https://docs.github.com/path").length, 2);
  const active = websiteRows(state, 3, "");
  assert.equal(active.length, 5);
  assert.equal(active.find((x) => x.app === "special.exe").r.action, "block");
  assert.equal(active.find((x) => x.r === child).list.length, 1);
  assert.equal(active.filter((x) => x.inherited === parent).length, 2);
  assert.equal(websiteRows(state, 2, "").length, 0);
  assert.equal(parentRule([child, specific, parent], "github.com"), parent);
  assert.equal(parentRule([child, specific], "docs.github.com"), undefined);
  assert.equal(JSON.stringify(state), before);
});
test("grouping is reversible, path-scoped and skips unrelated runtime processes and configured exceptions", () => {
  const entry = (path, name, installed = false, extra = {}) => ({
    name,
    path,
    running: true,
    installed,
    online: false,
    ...extra,
  });
  const apps = [
    entry("C:/Tools/Suite/Widget.exe", "Widget", true, {
      installDate: "2025-03-15",
      installRoot: "C:/Tools/Suite",
    }),
    entry("C:/Tools/Suite/WidgetHelper.exe", "WidgetHelper"),
    entry("C:/Tools/Suite/WidgetStatus.exe", "WidgetStatus"),
    entry("C:/Tools/Suite/node.exe", "node"),
    entry("D:/Portable/Widget.exe", "Widget"),
    entry("C:/Windows/System32/svchost.exe", "Service"),
    entry("C:/Windows/System32/ServiceHelper.exe", "ServiceHelper"),
    entry("C:/Apps/Photo/Photo.exe", "Photo", true, {
      installDate: "2026-02-01",
    }),
    entry("C:/Apps/Writer/Writer.exe", "Writer", true),
  ];
  const state = db(
    [
      fresh("", apps[0].path),
      { ...fresh("", "WidgetHelper.exe"), disabled: true },
    ],
    {
      connections: [
        flow("1", "", "Widget.exe"),
        flow("2", "", "WidgetStatus.exe"),
        flow("3", "", "C:/Gone.exe"),
      ],
    },
  );
  const rows = applicationRows(state, apps, 0, "");
  assert.equal(rows.length, 11);
  assert.equal(rows.find((x) => x.app === apps[0].path).list.length, 0);
  assert.equal(rows.find((x) => x.app === "Widget.exe").list.length, 1);
  assert.equal(rows.find((x) => x.app === apps[2].path).list.length, 1);
  const families = group(rows).filter((x) => x.members.length > 1);
  assert.equal(families.length, 1);
  assert.equal(families[0].members.length, 3);
  assert.deepEqual(missingPaths(families[0].members), [apps[2].path]);
  assert.equal(groupRows(rows, false).length, 11);
  const installed = applicationRows(state, apps, 4, "");
  assert.equal(installed.length, 3);
  const order = (sort) => groupRows(installed, true, sort).map((x) => x.name);
  assert.deepEqual(order("newest"), ["Photo", "Widget", "Writer"]);
  assert.deepEqual(order("oldest"), ["Widget", "Photo", "Writer"]);
  assert.deepEqual(order("name"), ["Photo", "Widget", "Writer"]);
  assert.equal(applicationRows(state, apps, 2, "").length, 3);
  assert.equal(applicationRows(state, apps, 3, "").length, 2);
});

test("relay traffic belongs to the game once, while websites keep the real owner", () => {
  const game = {
    app: "C:\\Games\\r5apex_dx12.exe",
    name: "Apex 英雄",
    links: [{ gamePort: 40123, acceleratorPort: 50234, network: "tcp" }],
    ports: [{ port: 3500, network: "udp", active: true }],
  };
  const d = {
    app: "C:\\Booster\\GuGuai.exe",
    name: "古怪加速器",
    running: true,
    games: [game],
  };
  const paths = [
    {
      name: "Apex",
      path: game.app,
      running: false,
      online: false,
      installed: true,
    },
  ];
  const apps = detectedApps(paths, [d]);
  assert.equal(paths.length, 1);
  assert.equal(paths[0].online, false);
  assert.equal(apps.length, 2);
  const relay = {
    ...flow("1", "node.test", d.app, ["Proxy"]),
    gameApp: game.app,
    gameName: game.name,
    accelerator: d.name,
    network: "udp",
    sourcePort: 45678,
    destinationPort: 3500,
  };
  const flows = [
    relay,
    flow("2", "updater.test", d.app),
    flow("3", "test.site", game.app),
  ];
  const scoped = fresh("node.test", d.app);
  const state = db([fresh("", game.app), scoped], { connections: flows });
  const app = applicationRows(state, apps, 0, "");
  assert.deepEqual(
    app.find((r) => r.app === game.app).list.map((c) => c.id),
    ["1", "3"],
  );
  assert.deepEqual(
    app.find((r) => r.app === d.app).list.map((c) => c.id),
    ["2"],
  );
  assert.equal(
    app.reduce((n, r) => n + r.list.length, 0),
    3,
  );
  assert.equal(websiteRows(state, 0, "")[0].list[0].app, d.app);
  assert.deepEqual(gameTraffic(flows, d, game), [relay]);
  assert.deepEqual(
    gameTraffic(flows, { ...d, app: "D:\\Other\\GuGuai.exe" }, game),
    [],
  );
  assert.equal(portText(relay), "UDP 45678 → 3500");
  for (const q of ["apex", "古怪", "3500", "45678", "guguai"])
    assert.ok(connectionText(relay).includes(q));
  for (const q of ["40123", "50234", "3500", "udp"])
    assert.ok(gameText(d, game).includes(q));
  assert.equal(applicationRows(state, [], 0, "")[0].app, game.app);
  assert.equal(
    applicationRows(state, [], 0, "").reduce((n, r) => n + r.list.length, 0),
    3,
  );
  assert.equal(portText(flow("a", "test.site", "app.exe")), "");
});

test("auto select an observed relay first, group engines, keep explicit pins and never guess between clients", () => {
  const game = {
    app: "C:\\Games\\cs2.exe",
    name: "Counter-Strike 2",
    running: true,
    source: "Steam",
  };
  const uu = {
    app: "C:\\UU\\uu.exe",
    name: "网易 UU",
    running: false,
    games: [],
  };
  const qi = {
    app: "C:\\Qi\\Qiyou.exe",
    name: "奇游加速器",
    running: false,
    games: [],
  };
  const engine = {
    ...uu,
    app: "C:\\UU\\UUEngine.exe",
    launcher: uu.app,
    running: true,
    games: [game],
  };
  const alias = choices([uu, qi, engine]);
  assert.equal(alias.length, 2);
  assert.equal(clientPath(alias[0]), uu.app);
  assert.equal(gameChoice(game, alias).selected.name, uu.name);
  assert.equal(gameChoice(game, [uu, qi]).selected, undefined);
  assert.equal(gameChoice(game, [uu]).selected, uu);
  assert.equal(
    gameChoice(game, [{ ...uu, running: true }, qi]).selected.name,
    uu.name,
  );
  assert.equal(
    gameChoice(game, [{ ...qi, running: true }, engine]).selected.name,
    uu.name,
  );
  assert.equal(
    gameChoice(game, [{ ...qi, running: true, games: [game] }, engine])
      .selected,
    undefined,
  );
  assert.equal(gameChoice(game, alias, qi.app).selected, qi);
  assert.equal(
    gameChoice(game, alias, "C:\\Old\\Gone.exe").selected,
    undefined,
  );
  assert.equal(gameChoice(game, []).selected, undefined);
  const unknown = {
    ...qi,
    name: "新品游戏加速器",
    app: "E:\\New\\Engine.exe",
    running: true,
    games: [game],
  };
  const hop = {
    ...flow("hop", "", game.app),
    relayApp: unknown.app,
    gameApp: game.app,
    accelerator: unknown.name,
  };
  assert.deepEqual(gameTraffic([hop], unknown, game), [hop]);
  assert.deepEqual(gameTraffic([hop], engine, game), []);
  assert.equal(uu.games.length, 0);
});

test("game settings change only the chosen installation and retain choices after processes exit", () => {
  const game = {
    app: "C:\\Steam\\cs2.exe",
    name: "Counter-Strike 2",
    source: "Steam",
    running: false,
  };
  const pin = "D:\\App\\UU.exe";
  const old = {
    ...fresh("", game.app),
    action: "named",
    target: "Group",
    backup: "Backup",
    disabled: true,
  };
  const other = { ...fresh("", "E:\\cs2.exe"), action: "proxy" };
  const scoped = fresh("site.test", game.app);
  const updated = gamePlan(game, [old, other, scoped], "accelerate", pin);
  assert.equal(updated.id, old.id);
  assert.equal(updated.gameMode, "accelerate");
  assert.equal(updated.accelerator, pin);
  assert.equal(updated.gamePorts, true);
  assert.equal(updated.action, "direct");
  assert.equal(updated.disabled, false);
  assert.equal(updated.target, "");
  assert.equal(updated.backup, "");
  assert.equal(old.action, "named");
  assert.equal(other.action, "proxy");
  const direct = gamePlan(game, [updated], "direct", pin);
  assert.equal(direct.id, updated.id);
  assert.equal(direct.gamePorts, false);
  assert.equal(direct.accelerator, pin);
  assert.equal(gameLibrary(db([direct])).length, 1);
  const state = db([direct], {
    gameLibrary: [game],
    accelerators: [{ games: [{ app: "cs2.exe", name: game.name }] }],
  });
  const rows = gameLibrary(state);
  assert.equal(rows.length, 1);
  assert.equal(rows[0].app, game.app);
  assert.equal(rows[0].source, "Steam");
  assert.ok(rows[0].running);
  assert.ok(!game.running);
});
