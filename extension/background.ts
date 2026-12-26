import { normalizeSite } from "../src/types";
import { web, safari } from "./api";
import { version as workerVersion } from "../package.json";
import { syncEdge } from "./edgeUpdate";
type Site = { domain: string; block: boolean; exact: boolean };
type Snapshot = {
  requestId?: number;
  edgeTarget?: string;
  protect: boolean;
  rules: Site[];
  error?: string;
  exit?: boolean;
};
const host = "io.winarter.bridge";
const api = web.declarativeNetRequest;
let previous = "";
let sequence = 0;
let pending = 0;
let deadline: ReturnType<typeof setTimeout> | undefined;
let revoked = false;
let changed: ReturnType<typeof setTimeout> | undefined;
let queued = false;
let waitingToReconnect = false;
let updates = Promise.resolve();
let channel: chrome.runtime.Port | undefined;
let timer: ReturnType<typeof setTimeout> | undefined;
let stopped = false;
async function identity() {
  const ua = navigator.userAgent;
  let name = /Firefox\//.test(ua)
    ? "firefox"
    : /Edg\//.test(ua)
      ? "edge"
      : /OPR\//.test(ua)
        ? "opera"
        : /Vivaldi\//.test(ua)
          ? "vivaldi"
          : /Safari\//.test(ua) && !/Chrome\//.test(ua)
            ? "safari"
            : "brave" in navigator
              ? "brave"
              : "chrome";
  const data = await web.storage.local.get(["profile", "browser"]);
  const key = data.profile || crypto.randomUUID();
  if (!data.profile) await web.storage.local.set({ profile: key });
  return (safari ? "safari" : data.browser || name) + ":" + key;
}
async function snapshot() {
  const result = new Set<string>();
  const tabsAccess =
    !revoked && (await web.permissions.contains({ permissions: ["tabs"] }));
  if (tabsAccess) {
    for (const tab of await web.tabs.query({})) {
      if (!tab.url || tab.incognito || !/^https?:\/\//i.test(tab.url)) continue;
      try {
        result.add(normalizeSite(tab.url));
      } catch {
        /* unsupported page */
      }
    }
  }
  return { tabsAccess, tabs: [...result].slice(0, 1000) };
}
async function protect(result: Snapshot) {
  if (result.error) return;
  const rows = result.protect ? result.rules : [];
  const sig = JSON.stringify(rows);
  if (sig === previous) return;
  const existing = await api.getDynamicRules();
  const addRules = rows.map((r, i) => ({
    id: i + 1,
    priority: rows.length - i,
    action: {
      type: (r.block
        ? "block"
        : "allow") as chrome.declarativeNetRequest.RuleActionType,
    },
    condition: {
      ...(r.exact
        ? {
            regexFilter:
              "^(https?|wss?)://([^/?#@]*@)?" +
              r.domain.replace(/\./g, "\\.") +
              "\\.?(:[0-9]+)?/",
          }
        : { requestDomains: [r.domain] }),
      resourceTypes: [
        "main_frame",
        "sub_frame",
        "stylesheet",
        "script",
        "image",
        "font",
        "object",
        "xmlhttprequest",
        "ping",
        "media",
        "websocket",
        "other",
      ] as chrome.declarativeNetRequest.ResourceType[],
    },
  }));
  await api.updateDynamicRules({
    removeRuleIds: existing.map((r) => r.id),
    addRules,
  });
  previous = sig;
}
async function status(text: string, title: string) {
  await web.action.setBadgeText({ text });
  await web.action.setTitle({ title });
}
function retry(delay = stopped ? 30000 : 3500, backoff = false) {
  if (timer) clearTimeout(timer);
  waitingToReconnect = backoff;
  timer = setTimeout(() => {
    waitingToReconnect = false;
    void sync();
  }, delay);
}
function cancelRequest() {
  pending = 0;
  clearTimeout(deadline);
  const old = channel;
  channel = undefined;
  // Clear the reference before disconnect. Late messages and disconnects
  // from the retired port must not clear a newer request's deadline.
  try {
    old?.disconnect();
  } catch {
    // The host may already have gone away.
  }
}
function lost(requestId: number) {
  if (!requestId || pending !== requestId) return;
  cancelRequest();
  retry(undefined, true);
  void status("?", "后台通信超时，正在重试 · 保留已有保护");
}
function received(msg: Snapshot, requestId: number) {
  if (
    !requestId ||
    pending !== requestId ||
    (msg?.requestId != null && msg.requestId !== requestId)
  )
    return;
  if (
    !msg ||
    (!msg.error &&
      (!Array.isArray(msg.rules) || typeof msg.protect !== "boolean"))
  ) {
    lost(requestId);
    return;
  }
  pending = 0;
  clearTimeout(deadline);
  stopped = !!msg.exit;
  retry(
    queued && !stopped && !msg.error ? 180 : undefined,
    !!msg.error || stopped,
  );
  // DNR updates are asynchronous. Keep accepted snapshots in arrival order.
  updates = updates.then(() => applySnapshot(msg)).catch(() => {});
}
async function applySnapshot(msg: Snapshot) {
  if (msg.error) return status("?", "后台未连接，请检查本机通信");
  try {
    if (api || msg.protect) await protect(msg);
    await status(
      msg.protect ? "!" : "",
      stopped
        ? "后台已退出"
        : msg.protect
          ? "Clash 异常 · 网站保护中"
          : "Winarter",
    );
  } catch {
    await status("×", "网站保护未生效，请检查扩展权限");
  }
  if (msg.edgeTarget && !msg.exit && !msg.protect && !safari)
    await syncEdge(msg.edgeTarget, workerVersion);
}
async function sync() {
  if (pending || waitingToReconnect) {
    queued = true;
    return;
  }
  clearTimeout(timer);
  clearTimeout(changed);
  queued = false;
  const requestId = ++sequence;
  pending = requestId;
  deadline = setTimeout(() => lost(requestId), 12000);
  try {
    const browser = await identity();
    if (pending !== requestId) return;
    const message = {
      kind: "sync",
      requestId,
      browser,
      runtimeVersion: web.runtime.getManifest().version,
      workerVersion,
      ...(await snapshot()),
    };
    // Permission can be revoked while tabs.query is in flight.
    if (pending !== requestId) return;
    if (safari) {
      received(await web.runtime.sendNativeMessage(host, message), requestId);
      return;
    }
    if (!channel) {
      const port = web.runtime.connectNative(host);
      channel = port;
      port.onDisconnect.addListener(() => {
        void web.runtime.lastError;
        if (channel !== port) return;
        channel = undefined;
        pending = 0;
        clearTimeout(deadline);
        if (!stopped) void status("?", "后台未连接 · 已有阻断可在扩展中解除");
        retry(undefined, true);
      });
      port.onMessage.addListener((msg: Snapshot) => {
        if (channel === port) received(msg, pending);
      });
    }
    channel.postMessage(message);
  } catch {
    lost(requestId);
  }
}
web.runtime.onMessage.addListener((msg, sender, reply) => {
  if (
    (sender.id && sender.id !== web.runtime.id) ||
    sender.url !== web.runtime.getURL("popup.html")
  )
    return false;
  if (msg.kind === "clear") {
    if (!api) {
      reply({ error: "当前浏览器不支持网站过滤" });
      return false;
    }
    api
      .getDynamicRules()
      .then(async (rs) => {
        await api.updateDynamicRules({ removeRuleIds: rs.map((r) => r.id) });
        previous = "";
        reply({ ok: true });
      })
      .catch((e) => reply({ error: String(e) }));
    return true;
  }
  if (
    !["get", "set", "remove", "open"].includes(msg.kind) &&
    !(safari && msg.kind === "pair")
  )
    return false;
  identity()
    .then((browser) => web.runtime.sendNativeMessage(host, { ...msg, browser }))
    .then((result) => {
      if (stopped || msg.kind === "open") {
        stopped = false;
        retry();
      }
      reply(result);
    })
    .catch(() =>
      reply({ error: "本机通信未连接，请在 Winarter 设置中注册通信。" }),
    );
  return true;
});
web.alarms.onAlarm.addListener(() => {
  if (!pending && !channel) sync();
});
web.alarms.create("connect", { periodInMinutes: 1 });
web.runtime.onStartup.addListener(sync);
// Keep the periodic heartbeat, but reflect a navigation or closed tab
// promptly. Avoid sending a new snapshot on each loading/title update.
function tabsChanged() {
  if (changed) clearTimeout(changed);
  changed = setTimeout(sync, 180);
}
web.tabs.onUpdated?.addListener((_id, info, tab) => {
  if (info.url && !tab.incognito) tabsChanged();
});
web.tabs.onRemoved?.addListener(tabsChanged);
web.tabs.onReplaced?.addListener(tabsChanged);
function tabsPermission(removed: boolean) {
  revoked = removed;
  if (pending) cancelRequest();
  void sync();
}
web.permissions.onAdded?.addListener((p) => {
  if (p?.permissions?.includes("tabs") !== false) tabsPermission(false);
});
web.permissions.onRemoved?.addListener((p) => {
  if (p?.permissions?.includes("tabs") !== false) tabsPermission(true);
});
sync();
