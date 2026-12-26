import test from "node:test";
import assert from "node:assert/strict";
import { runInNewContext } from "node:vm";
import { buildSync } from "esbuild";
import { readFileSync } from "node:fs";

const packaged = JSON.parse(readFileSync("package.json", "utf8")).version;

// Run the real background entry point with only WebExtension APIs and the
// clock replaced. No browser, user profile, native process or network access.
function event() {
  const listeners = [];
  return {
    addListener: (fn) => listeners.push(fn),
    emit: (...args) => listeners.forEach((fn) => fn(...args)),
  };
}
const flush = () => new Promise((resolve) => setImmediate(resolve));
const empty = { protect: false, rules: [] };
const protect = {
  protect: true,
  rules: [{ domain: "guard.test", block: true, exact: false }],
};
async function boot({
  safari = false,
  deferTabs = false,
  version = packaged,
  disk = packaged,
  storage = {},
  agent = "Edg/131",
} = {}) {
  const code = buildSync({
    entryPoints: ["extension/background.ts"],
    bundle: true,
    format: "iife",
    write: false,
    define: { __SAFARI__: String(safari) },
  }).outputFiles[0].text;
  const ports = [],
    posted = [],
    updates = [],
    timers = new Map();
  const tabs = [
    { url: "https://visible.test/path?discard=yes" },
    { url: "https://private.test", incognito: true },
    { url: "edge://config" },
  ];
  let now = 0,
    counter = 0,
    finishQuery;
  async function advance(ms) {
    const until = now + ms;
    for (;;) {
      const next = [...timers].sort(([, a], [, b]) => a.at - b.at)[0];
      if (!next || next[1].at > until) break;
      now = next[1].at;
      timers.delete(next[0]);
      next[1].run();
      await flush();
    }
    now = until;
  }
  const runtime = {
    id: "glflgjjfphjaeglhlcogcigiamipdnek",
    getManifest: () => ({ version }),
    getURL: (path) =>
      "chrome-extension://glflgjjfphjaeglhlcogcigiamipdnek/" + path,
    reloads: 0,
    reload() {
      this.reloads++;
    },
    onMessage: event(),
    onStartup: event(),
    connectNative: () => {
      const port = {
        onMessage: event(),
        onDisconnect: event(),
        postMessage: (message) =>
          posted.push({
            message,
            reply: (result) => port.onMessage.emit(result),
          }),
        disconnect: () => {
          port.closed = true;
          port.onDisconnect.emit();
        },
      };
      ports.push(port);
      return port;
    },
    sendNativeMessage: (_host, message) =>
      new Promise((reply) => posted.push({ message, reply })),
  };
  const api = {
    runtime,
    alarms: { create() {}, onAlarm: event() },
    action: { setBadgeText() {}, setTitle() {} },
    storage: {
      local: {
        get: async () => ({ profile: "one", ...storage }),
        set: async (v) => Object.assign(storage, v),
      },
    },
    permissions: {
      contains: async () => true,
      onAdded: event(),
      onRemoved: event(),
    },
    tabs: {
      onRemoved: event(),
      onUpdated: event(),
      onReplaced: event(),
      query: async () => {
        if (!deferTabs) return tabs;
        deferTabs = false;
        return new Promise((resolve) => {
          finishQuery = () => resolve(tabs);
        });
      },
    },
    declarativeNetRequest: {
      getDynamicRules: async () => [],
      updateDynamicRules: async (change) => updates.push(change.addRules),
    },
  };
  runInNewContext(code, {
    URL,
    chrome: api,
    navigator: { userAgent: agent },
    fetch: async (url) => {
      assert.equal(url, runtime.getURL("manifest.json"));
      return {
        ok: true,
        json: async () => ({ name: "Winarter", version: disk }),
      };
    },
    setTimeout: (run, ms) => {
      timers.set(++counter, { run, at: now + ms });
      return counter;
    },
    clearTimeout: (id) => timers.delete(id),
  });
  await flush();
  return { api, ports, posted, updates, advance, finishQuery };
}

test("a live Edge worker reloads a staged upgrade once, even if the old worker comes right back", async () => {
  const storage = {};
  for (let i = 0; i < 2; i++) {
    const { api, posted } = await boot({ version: "0.1.12", storage });
    posted[0].reply({ ...empty, edgeTarget: packaged });
    await flush();
    assert.equal(api.runtime.reloads, i === 0 ? 1 : 0);
  }
});

test("the next package also repairs a new manifest with an old in-memory worker", async () => {
  const next = packaged.replace(/\d+$/, (n) => String(Number(n) + 1));
  const storage = { edgeReload: packaged };
  const { api, posted } = await boot({ version: next, disk: next, storage });
  assert.equal(posted[0].message.runtimeVersion, next);
  assert.equal(posted[0].message.workerVersion, packaged);
  posted[0].reply({ ...empty, edgeTarget: next });
  await flush();
  assert.equal(api.runtime.reloads, 1);
  assert.equal(storage.edgeReload, next);
});

test("unrelated browsers, incomplete updates, outages, downgrades and late replies never reload", async () => {
  for (const [opts, reply, target = packaged] of [
    [{ version: packaged }, empty],
    [{}, empty, "0.1.9"],
    [{}, empty, "invalid"],
    [{ agent: "Chrome/131" }, empty],
    [{ disk: "0.1.12" }, empty],
    [{ version: "1.0.0" }, empty],
    [{ version: "false" }, empty],
    [{}, protect],
    [{}, { ...empty, exit: true }],
    [{}, { ...empty, error: "offline" }],
    [{}, { ...empty, requestId: 999 }],
    [{ safari: true }, empty],
  ]) {
    const { api, posted } = await boot({ version: "0.1.12", ...opts });
    posted[0].reply({ ...reply, edgeTarget: target });
    await flush();
    assert.equal(api.runtime.reloads, 0);
  }
});

test("packaged legacy updater refreshes only its own Edge extension window and needs no tab permission", async () => {
  const code = buildSync({
    entryPoints: ["extension/edgeBootstrap.ts"],
    bundle: true,
    format: "iife",
    write: false,
    define: { __SAFARI__: "false" },
  }).outputFiles[0].text;
  for (const [hash, expected] of [
    ["", 0],
    ["#update-0123456789abcdef0123456789abcdef", 1],
  ]) {
    const { api } = await boot({ version: "0.1.12" });
    const path = api.runtime.getURL("edge-update.html");
    let closed = 0;
    runInNewContext(code, {
      chrome: api,
      navigator: { userAgent: "Edg/131" },
      location: { href: path + hash, hash },
      window: {
        close() {
          closed++;
        },
      },
      fetch: async () => ({
        ok: true,
        json: async () => ({ name: "Winarter", version: packaged }),
      }),
    });
    await flush();
    assert.equal(api.runtime.reloads, expected);
    assert.equal(closed, expected);
  }
});

test("an Edge upgrade waits for the protection to clear without losing rules", async () => {
  const { api, posted, updates, advance } = await boot({ version: "0.1.12" });
  posted[0].reply({ ...protect, edgeTarget: packaged });
  await flush();
  assert.equal(updates.at(-1).length, 1);
  assert.equal(api.runtime.reloads, 0);
  await advance(3500);
  posted[1].reply({ ...empty, edgeTarget: packaged });
  await flush();
  assert.equal(api.runtime.reloads, 1);
});

test("every Edge heartbeat identifies the running manifest and the worker build, even without tab access", async () => {
  const { api, posted } = await boot({ version: "0.1.12" });
  api.permissions.onRemoved.emit({ permissions: ["tabs"] });
  await flush();
  assert.equal(posted.length, 2);
  for (const { message } of posted) {
    assert.equal(message.runtimeVersion, "0.1.12");
    assert.equal(message.workerVersion, packaged);
  }
  assert.equal(posted[1].message.tabsAccess, false);
});

test("silent native host times out once, keeps protection and ignores stale messages", async () => {
  const { api, ports, posted, updates, advance } = await boot();
  assert.equal(posted.length, 1);
  assert.deepEqual([...posted[0].message.tabs], ["visible.test"]);
  posted[0].reply(protect); // Legacy host without a requestId.
  await flush();
  assert.equal(updates[0].length, 1);
  await advance(3500);
  assert.equal(posted.length, 2);
  for (let i = 0; i < 5; i++) {
    api.alarms.onAlarm.emit();
    api.tabs.onRemoved.emit();
  }
  await advance(12000);
  assert.equal(ports[0].closed, true);
  assert.equal(posted.length, 2);
  api.tabs.onRemoved.emit();
  api.alarms.onAlarm.emit();
  await advance(3499);
  assert.equal(posted.length, 2);
  await advance(1);
  assert.equal(posted.length, 3);
  assert.equal(ports.length, 2);
  posted[1].reply(empty);
  ports[0].onDisconnect.emit();
  posted[2].reply({ ...empty, requestId: posted[1].message.requestId });
  await flush();
  assert.equal(updates.length, 1);
  posted[2].reply({ ...empty, requestId: posted[2].message.requestId });
  await flush();
  assert.deepEqual(
    updates.map((x) => x.length),
    [1, 0],
  );
  ports[1].disconnect();
  await advance(3500);
  assert.equal(posted.length, 4);
  assert.equal(ports.length, 3);
});

test("tab revocation discards an in-flight query before it can post and re-grant restores sync", async () => {
  const { api, posted, finishQuery } = await boot({ deferTabs: true });
  assert.equal(posted.length, 0);
  api.permissions.onRemoved.emit({ permissions: ["tabs"] });
  await flush();
  assert.equal(posted.length, 1);
  assert.equal(posted[0].message.tabsAccess, false);
  assert.equal(posted[0].message.tabs.length, 0);
  finishQuery();
  await flush();
  assert.equal(posted.length, 1);
  api.permissions.onAdded.emit({ permissions: ["tabs"] });
  await flush();
  assert.equal(posted.length, 2);
  assert.deepEqual([...posted[1].message.tabs], ["visible.test"]);
});

test("Safari one-shot sync ignores a reply received after the deadline", async () => {
  const { posted, updates, advance } = await boot({ safari: true });
  assert.equal(posted[0].message.browser, "safari:one");
  await advance(15500);
  assert.equal(posted.length, 2);
  posted[1].reply(protect);
  await flush();
  posted[0].reply(empty);
  await flush();
  assert.deepEqual(
    updates.map((x) => x.length),
    [1],
  );
});
