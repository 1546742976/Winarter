import { normalizeSite } from "../src/types";
type Site = { domain: string; block: boolean; exact: boolean };
type Snapshot = { protect: boolean; rules: Site[]; error?: string };
const host = "io.winarter.bridge";
const api = chrome.declarativeNetRequest;
let previous = "",
  pending = false;
let channel: chrome.runtime.Port | undefined;
let timer: ReturnType<typeof setTimeout> | undefined;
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
          : "brave" in navigator
            ? "brave"
            : "chrome";
  const data = await chrome.storage.local.get(["profile", "browser"]);
  const key = data.profile || crypto.randomUUID();
  if (!data.profile) await chrome.storage.local.set({ profile: key });
  return (data.browser || name) + ":" + key;
}
async function snapshot() {
  const result = new Set<string>();
  if (await chrome.permissions.contains({ permissions: ["tabs"] })) {
    for (const tab of await chrome.tabs.query({})) {
      if (!tab.url || tab.incognito || !/^https?:\/\//i.test(tab.url)) continue;
      try {
        result.add(normalizeSite(tab.url));
      } catch {
        /* unsupported page */
      }
    }
  }
  return [...result].slice(0, 1000);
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
      type: r.block ? api.RuleActionType.BLOCK : api.RuleActionType.ALLOW,
    },
    condition: {
      ...(r.exact
        ? {
            regexFilter:
              "^https?://" + r.domain.replace(/\./g, "\\.") + "(:[0-9]+)?/",
          }
        : { requestDomains: [r.domain] }),
      resourceTypes: Object.values(api.ResourceType).filter(
        (t) => !["webtransport", "webbundle"].includes(t),
      ),
    },
  }));
  await api.updateDynamicRules({
    removeRuleIds: existing.map((r) => r.id),
    addRules,
  });
  previous = sig;
}
async function status(text: string, title: string) {
  await chrome.action.setBadgeText({ text });
  await chrome.action.setTitle({ title });
}
function retry() {
  if (timer) clearTimeout(timer);
  timer = setTimeout(sync, 3500);
}
async function sync() {
  if (pending) return;
  pending = true;
  try {
    if (!channel) {
      const port = chrome.runtime.connectNative(host);
      channel = port;
      port.onDisconnect.addListener(() => {
        void chrome.runtime.lastError;
        if (channel === port) channel = undefined;
        pending = false;
        void status("?", "后台未连接 · 已有阻断可在扩展中解除");
        retry();
      });
      port.onMessage.addListener((msg: Snapshot) => {
        pending = false;
        retry();
        if (msg.error) {
          void status("?", "后台未运行，点击启动");
          return;
        }
        protect(msg)
          .then(() =>
            status(
              msg.protect ? "!" : "",
              msg.protect ? "Clash 异常 · 网站保护中" : "Winarter",
            ),
          )
          .catch(() => status("×", "网站保护未生效，请检查扩展权限"));
      });
    }
    channel.postMessage({
      kind: "sync",
      browser: await identity(),
      tabs: await snapshot(),
    });
  } catch {
    pending = false;
    retry();
  }
}
chrome.runtime.onMessage.addListener((msg, sender, reply) => {
  if (sender.id !== chrome.runtime.id || sender.tab) return false;
  if (msg.kind === "clear") {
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
  if (!["get", "set", "remove", "open"].includes(msg.kind)) return false;
  identity()
    .then((browser) =>
      chrome.runtime.sendNativeMessage(host, { ...msg, browser }, (result) => {
        const err = chrome.runtime.lastError;
        reply(
          err
            ? { error: "本机通信未连接，请在 Winarter 设置中注册通信。" }
            : result,
        );
      }),
    )
    .catch((e) => reply({ error: String(e) }));
  return true;
});
chrome.alarms.onAlarm.addListener(() => {
  if (!channel) sync();
});
chrome.alarms.create("connect", { periodInMinutes: 1 });
chrome.runtime.onStartup.addListener(sync);
chrome.permissions.onAdded.addListener(sync);
chrome.permissions.onRemoved.addListener(sync);
sync();
