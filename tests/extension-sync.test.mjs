import test from "node:test";
import assert from "node:assert/strict";
import { runInNewContext } from "node:vm";
import { buildSync } from "esbuild";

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
async function boot({ safari = false, deferTabs = false } = {}) {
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
    storage: { local: { get: async () => ({ profile: "one" }) } },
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
    navigator: { userAgent: "Edg/131" },
    setTimeout: (run, ms) => {
      timers.set(++counter, { run, at: now + ms });
      return counter;
    },
    clearTimeout: (id) => timers.delete(id),
  });
  await flush();
  return { api, ports, posted, updates, advance, finishQuery };
}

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
