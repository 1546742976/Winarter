import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, existsSync } from "node:fs";
import { buildSync } from "esbuild";
import { createHash } from "node:crypto";
import { runInNewContext } from "node:vm";
const text = buildSync({
  entryPoints: ["src/types.ts"],
  write: false,
  bundle: true,
  format: "esm",
}).outputFiles[0].text;
const model = await import(
  "data:text/javascript;base64," + Buffer.from(text).toString("base64")
);
// Exercise the actual JSX callbacks without mounting a WebView or starting
// the desktop worker. Only hooks and unrelated child components are stubbed.
function appControls(view, store) {
  const code = buildSync({
    entryPoints: ["src/" + view + ".tsx"],
    bundle: true,
    write: false,
    format: "cjs",
    external: [
      "react",
      "lucide-react",
      "./store",
      "./api",
      "./traffic",
      "./proxy",
      "./games",
      "./edgePanel",
      "./groups",
    ],
  }).outputFiles[0].text;
  const jsx = (type, props) => ({ type, props });
  const module = { exports: {} };
  const stubs = {
    "react/jsx-runtime": { jsx, jsxs: jsx },
    react: {
      useState: (v) => [typeof v === "function" ? v() : v, () => {}],
      useMemo: (fn) => fn(),
      useEffect: () => {},
    },
    "./store": { useApp: () => store },
    "./traffic": {
      useTrafficFilter: (filtered) => ({ filtered, filter: "all" }),
    },
  };
  runInNewContext(code, {
    module,
    require: (id) => stubs[id] || {},
    crypto,
    URL,
  });
  const root =
    view === "manage"
      ? module.exports.Manage({ sites: false })
      : view === "settings"
        ? module.exports.Options({ guard: true })
        : module.exports.Dashboard();
  function* controls(node) {
    if (Array.isArray(node)) {
      for (const child of node) yield* controls(child);
    } else if (node?.props) {
      yield node.props;
      yield* controls(node.props.children);
    }
  }
  return [...controls(root)];
}
test("same-region failover is enabled for old policies and toggles without editing rules", () => {
  let saved;
  const state = {
    ...model.blank,
    online: true,
    linked: true,
    applied: true,
    mode: "rule",
    blockedProxyRules: 0,
    regionSwitches: [{ from: "JP 1", to: "JP 2" }],
  };
  const controls = (policy) =>
    appControls("settings", {
      state: { ...state, policy },
      save: (p) => {
        saved = p;
      },
    });
  const button = (policy) =>
    controls(policy).find((p) => p["aria-label"] === "同地区自动切换");
  assert.equal(button(state.policy)["aria-pressed"], true);
  button(state.policy).onClick();
  assert.equal(saved.sameRegion, false);
  assert.equal(saved.rules, state.policy.rules);
  assert.equal(button(saved)["aria-pressed"], false);
  button(saved).onClick();
  assert.equal(saved.sameRegion, true);
  assert.equal(model.proxyRetryLabel(state, ""), "已切换同地区");
  assert.match(model.proxyRetryMessage(state), /JP 2/);
  assert.equal(
    model.proxyRetryLabel({ ...state, blockedProxyRules: 1 }, ""),
    "1 条阻断",
  );
});
test("proxy recovery uses the dashboard action and never calls the connection closer", () => {
  let retries = 0;
  const live = {
    ...model.blank,
    linked: true,
    online: true,
    mode: "rule",
    applied: true,
    blockedProxyRules: 80,
  };
  const button = (busy) =>
    appControls("dashboard", {
      state: live,
      error: "",
      busy,
      retryingProxy: busy,
      retryProxy: () => retries++,
      reconnect: () => assert.fail("must not close existing connections"),
    }).find((x) => x["aria-label"] === "代理阻断重连");
  assert.equal(button(false).disabled, false);
  button(false).onClick();
  assert.equal(retries, 1);
  assert.ok(button(true).disabled && button(true)["aria-busy"]);
  assert.equal(model.proxyRetryLabel(live, ""), "80 条阻断");
  assert.equal(model.proxyRetryLabel(live, "timeout"), "后台离线");
  assert.match(model.proxyRetryMessage(live), /仍有 80 条/);
  for (const [fields, text] of [
    [{ linked: false }, /尚未接入/],
    [{ online: false }, /未连上/],
    [{ mode: "global" }, /规则模式/],
    [{ applied: false }, /尚未确认/],
    [{ recoveryPending: true }, /尚未完成/],
    [{ fault: "同步暂停" }, /同步暂停/],
    [{ blockedProxyRules: null }, /尚未确认/],
    [{ blockedProxyRules: 0, warnings: ["备用"] }, /备用策略/],
    [{ blockedProxyRules: 0 }, /无自动阻断/],
  ])
    assert.match(model.proxyRetryMessage({ ...live, ...fields }), text);
});
test("management and dashboard callbacks only edit or cancel the selected installation", () => {
  const apps = ["C:/Old/Player.exe", "D:/New/Player.exe"].map((path) => ({
    path,
    name: "Player",
    installed: true,
  }));
  const shared = { ...model.fresh("", "Player.exe"), action: "direct" };
  let saved, edit, removed;
  const state = {
    ...model.blank,
    policy: { ...model.blank.policy, rules: [shared] },
    connections: apps.map(({ path }) => ({ app: path, chain: ["DIRECT"] })),
  };
  const store = {
    query: "",
    state,
    apps,
    upsert: (x) => (saved = x),
    edit: (x) => (edit = x),
    remove: (x) => (removed = x),
  };
  const list = appControls("manage", store);
  list
    .find((x) => x["aria-label"] === "Player代理")
    .onClick({ stopPropagation() {} });
  assert.equal(saved.app, apps[0].path);
  assert.notEqual(saved.id, shared.id);
  assert.equal(model.appRule([saved, shared], apps[1].path), shared);
  list.find((x) => x.children === "高级设置 ›").onClick();
  assert.equal(edit.app, apps[0].path);
  assert.notEqual(edit.id, shared.id);
  assert.equal(
    list.some((x) => x.children === "取消设置"),
    false,
  );
  list.find((x) => x.children === "编辑全部同名程序的规则").onClick();
  assert.equal(edit.id, shared.id);
  const disabled = { ...saved, disabled: true };
  state.policy.rules = [disabled, shared];
  const dashboard = appControls("dashboard", store);
  const selects = dashboard.filter(
    (x) => x["aria-label"] === "Player.exe 策略",
  );
  assert.deepEqual(
    selects.map((x) => x.value),
    ["direct", "direct"],
  );
  selects[0].onChange({ target: { value: "proxy" } });
  assert.equal(saved.id, disabled.id);
  assert.equal(saved.disabled, false);
  appControls("manage", store)
    .find((x) => x.children === "取消设置")
    .onClick();
  assert.equal(removed.id, disabled.id);
  assert.equal(shared.action, "direct");
});
test("Windows uses the rule list drag handler in both the release and the WebView2 test", () => {
  for (const config of ["src-tauri/tauri.conf.json", "tests/webview.json"]) {
    const main = JSON.parse(readFileSync(config, "utf8")).app.windows[0];
    assert.equal(main.dragDropEnabled, false);
  }
});
test("only host is stored", () => {
  assert.equal(
    model.normalizeSite("HTTPS://github.COM:443/path?key=ignored"),
    "github.com",
  );
  assert.equal(model.normalizeSite("文档.测试"), "xn--7dvp7d.xn--0zwm56d");
  for (const value of [
    "https://user@host.test",
    "file:///a",
    "http://127.0.0.1",
  ])
    assert.throws(() => model.normalizeSite(value));
});
test("suffix and application boundaries", () => {
  const r = model.fresh("github.com", "chrome.exe");
  assert.equal(
    model.matches(r, { app: "C:/apps/chrome.exe", host: "docs.github.com" }),
    true,
  );
  assert.equal(
    model.matches(r, { app: "chrome.exe", host: "badgithub.com" }),
    false,
  );
  assert.equal(
    model.matches(r, { app: "msedge.exe", host: "github.com" }),
    false,
  );
  assert.equal(
    model.matches(
      { ...r, exact: true },
      { app: "chrome.exe", host: "docs.github.com" },
    ),
    false,
  );
  assert.equal(model.observed([]), "未观察到");
});
test("traffic filters separate app settings from observed routes", () => {
  const path = "C:\\Apps\\Chat.exe";
  const rule = model.fresh("", path);
  const direct = { ...model.fresh("", "chat.exe"), action: "direct" };
  const scoped = { ...direct, domain: "site.test" };
  assert.equal(model.appRule([scoped, direct, rule], path), direct);
  assert.equal(
    model.appRule([{ ...direct, disabled: true }, rule], path),
    rule,
  );
  assert.equal(model.appRule([scoped, rule], "D:\\Apps\\Chat.exe"), undefined);
  assert.equal(model.ruleDirection(direct), "direct");
  assert.equal(model.ruleDirection({ ...rule, action: "named" }), "proxy");
  assert.equal(model.ruleDirection({ ...rule, disabled: true }), "unset");
  assert.equal(model.ruleDirection(), "unset");
  for (const action of ["block", "follow"])
    assert.equal(model.ruleDirection({ ...rule, action }), "other");
  const flows = [
    { chain: ["DIRECT", "Default"] },
    { chain: ["Node", "Proxy"] },
  ];
  assert.deepEqual([...model.trafficDirections(flows)], ["direct", "proxy"]);
  assert.equal(model.route(flows[0]), "经 Clash 直连");
  assert.equal(model.route({ ...flows[0], bypass: true }), "绕过 Clash");
  assert.equal(model.route(flows[1]), "Node");
  assert.equal(
    model.connectionDirection({ ...flows[0], bypass: true }),
    "direct",
  );
  assert.equal(model.trafficLabel(flows), "直连 / 代理");
  assert.equal(model.trafficLabel([]), "暂无连接");
  assert.equal(model.connectionDirection({ chain: null }), "unset");
  assert.equal(model.connectionDirection({ chain: ["REJECT"] }), "other");
  assert.equal(model.connectionDirection({ chain: ["REJECT-DROP"] }), "other");
  assert.equal(
    model.trafficLabel([{ chain: ["one"] }, { chain: ["two"] }]),
    "代理",
  );
});
test("native browser IDs and permission boundaries", () => {
  const code = readFileSync("src-tauri/src/platform.rs", "utf8");
  for (const browser of ["chromium", "firefox", "safari"]) {
    const dir = "src-tauri/extensions/" + browser + "/";
    const m = JSON.parse(readFileSync(dir + "manifest.json", "utf8"));
    assert.ok(
      !m.permissions.includes("tabs") &&
        m.optional_permissions.includes("tabs"),
    );
    assert.ok(!m.permissions.includes("history") && !m.host_permissions);
    assert.ok(
      existsSync(dir + "popup.js") && existsSync(dir + "background.js"),
    );
    if (m.key) {
      const id = createHash("sha256")
        .update(Buffer.from(m.key, "base64"))
        .digest("hex")
        .slice(0, 32)
        .split("")
        .map((x) => String.fromCharCode(97 + parseInt(x, 16)))
        .join("");
      assert.ok(code.includes(id));
    }
    if (browser === "firefox")
      assert.ok(code.includes(m.browser_specific_settings.gecko.id));
  }
});
