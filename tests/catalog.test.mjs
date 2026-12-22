import { test } from "node:test";
import assert from "node:assert/strict";
import { buildSync } from "esbuild";
const bundle = buildSync({
  stdin: {
    contents:
      'export * from "./src/catalog"; export * from "./src/sites"; export * from "./src/types";',
    resolveDir: process.cwd(),
  },
  bundle: true,
  format: "esm",
  write: false,
}).outputFiles[0].text;
const {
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
