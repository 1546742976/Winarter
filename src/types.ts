export type Action = "direct" | "proxy" | "follow" | "named" | "block";
export type Rule = {
  automatic?: boolean;
  id: string;
  domain: string;
  app: string;
  action: Action;
  target: string;
  backup: string;
  exact: boolean;
  disabled: boolean;
  gamePorts?: boolean;
  acceleratorBypass?: boolean;
  gameMode?: "direct" | "accelerate";
  accelerator?: string;
};
export type Policy = {
  rules: Rule[];
  manual: boolean;
  appsFirst: boolean;
  edgeAuto?: boolean;
  defaultProxy: string;
  sameRegion?: boolean;
  lastResort: Action;
  protect: boolean;
  keepDirect?: boolean;
  bypassClash?: boolean;
  history: boolean;
  historyPaused: boolean;
};
export type AppInfo = {
  name: string;
  path: string;
  running: boolean;
  online: boolean;
  installed: boolean;
  installDate?: string;
  installRoot?: string;
  directoryCreatedMs?: number;
};
export type Connection = {
  id: string;
  host: string;
  app: string;
  chain: string[];
  download: number;
  upload: number;
  rule: string;
  bypass?: boolean;
  forwarded?: boolean;
  network?: "tcp" | "udp";
  sourcePort?: number;
  destinationPort?: number;
  gameApp?: string;
  gameName?: string;
  gameInstance?: string;
  relayApp?: string;
  accelerator?: string;
};
export type GameSession = {
  name: string;
  app: string;
  instance?: string;
  links: {
    network: "tcp" | "udp";
    family?: number;
    gamePort: number;
    acceleratorPort: number;
  }[];
  ports: { network: "tcp" | "udp"; port: number; active: boolean }[];
};
export type Accelerator = {
  name: string;
  app: string;
  launcher?: string;
  running: boolean;
  ambiguous: boolean;
  games: GameSession[];
};
export type LibraryGame = {
  name: string;
  app: string;
  source: string;
  running: boolean;
};
export type Conflict = { index: number; by: number; same: boolean };
export type EdgeUpdate = {
  expected: string;
  versions: string[];
  workers: string[];
  profiles: number;
  confirmed: number;
  verified: boolean;
};
export type EdgeSite = {
  domain: string;
  app: string;
  tab: boolean;
  source: "automatic" | "subscription" | "site" | "app";
  action: Action;
  fallback: boolean;
  ruleId?: string | null;
};
export type State = {
  edge?: {
    profiles: number;
    granted: number;
    sites: EdgeSite[];
    exe: string;
    update?: EdgeUpdate;
  };
  platform?: string;
  policy: Policy;
  rev: number;
  linked: boolean;
  pendingSync?: boolean;
  recoveryPending?: boolean;
  directStatus?: string;
  bypassPort?: number;
  bypassStatus?: string;
  bypassCount?: number;
  legacyDirectCount?: number;
  tun?: boolean | null;
  online: boolean;
  applied: boolean;
  mode: string;
  version: string;
  transport: "" | "servicePipe" | "pipe" | "unix" | "http";
  targets: string[];
  suggestion: string;
  processOff: boolean;
  blockedProxyRules?: number | null;
  regionSwitches?: { from: string; to: string }[];
  warnings: string[];
  fault: string;
  guard: string;
  speed: number[];
  totals: number[];
  connections: Connection[];
  connectionCount: number;
  history: string[];
  historyFault: boolean;
  tabs: string[];
  browsers: number;
  conflicts: Conflict[];
  accelerators?: Accelerator[];
  gameLibrary?: LibraryGame[];
  unresolvedGames?: string[];
  gameRoutes?: string[];
  gameError?: string;
};
export const blank: State = {
  policy: {
    rules: [],
    manual: false,
    appsFirst: false,
    defaultProxy: "",
    lastResort: "block",
    protect: true,
    history: false,
    historyPaused: false,
  },
  rev: 0,
  linked: false,
  online: false,
  applied: false,
  mode: "",
  version: "",
  transport: "",
  targets: [],
  suggestion: "",
  processOff: false,
  warnings: [],
  fault: "",
  guard: "等待接入",
  speed: [0, 0],
  totals: [0, 0],
  connections: [],
  connectionCount: 0,
  history: [],
  historyFault: false,
  tabs: [],
  browsers: 0,
  conflicts: [],
};
export const base = (s: string) => s.split(/[/\\]/).pop() || "";
// The backend supplies the platform. Display searches can ignore case, but
// executable identity, including a bare process name, is case sensitive on Linux.
export const appKey = (app: string, platform?: string) =>
  platform === "linux" ? app : app.toLowerCase();
export const eq = (a: string, b: string, platform?: string) =>
  appKey(a, platform) === appKey(b, platform);
export const flowApp = (c: Connection) => c.gameApp || c.app;
export const appMatch = (rule: string, value: string, platform?: string) =>
  !rule || eq(rule, /[\\/]/.test(rule) ? value : base(value), platform);
export const hostMatch = (r: Rule, h: string) =>
  !r.domain || h === r.domain || (!r.exact && h.endsWith("." + r.domain));
export const matches = (r: Rule, c: Connection, platform?: string) =>
  !r.disabled && appMatch(r.app, c.app, platform) && hostMatch(r, c.host);
export function proxyRetryLabel(s: State, error: string) {
  if (error) return "后台离线";
  if (!s.linked) return "未接入";
  if (!s.online) return "Clash 离线";
  if (!s.applied || s.blockedProxyRules == null) return "待确认";
  if (!s.blockedProxyRules && s.regionSwitches?.length) return "已切换同地区";
  return s.blockedProxyRules ? `${s.blockedProxyRules} 条阻断` : "无自动阻断";
}
export function proxyRetryMessage(s: State) {
  if (!s.linked) return "尚未接入 Clash，请先在设置中接入";
  if (s.recoveryPending) return s.fault || "上次同步尚未完成，请检查 Clash";
  if (!s.online) return "未连上 Clash，请检查 Clash Verge 是否正在运行";
  if (s.fault) return s.fault;
  if (s.mode.toLowerCase() !== "rule") return "请将 Clash 切换到规则模式后重试";
  if (!s.applied || s.blockedProxyRules == null)
    return "尚未确认规则已加载，请检查 Clash";
  if (s.blockedProxyRules)
    return `仍有 ${s.blockedProxyRules} 条代理规则被阻断，请检查节点或备用策略`;
  if (s.regionSwitches?.length)
    return `正在使用同地区节点 · ${s.regionSwitches[0].to}`;
  if (s.warnings.length) return "当前无自动阻断，部分代理仍在使用备用策略";
  return "代理规则已加载，无自动阻断。可重试刚才失败的请求";
}
export function fresh(domain = "", app = ""): Rule {
  return {
    id: crypto.randomUUID(),
    domain,
    app,
    action: "proxy",
    target: "",
    backup: "",
    exact: false,
    disabled: false,
  };
}
export const label = (r?: Rule) =>
  !r
    ? "未设置"
    : r.disabled
      ? "已停用"
      : r.action === "named"
        ? r.target
        : {
            proxy: "默认代理",
            direct: "直连",
            block: "阻断",
            follow: "跟随 Clash",
          }[r.action];
export const title = (r: Rule) =>
  [r.domain, base(r.app)].filter(Boolean).join(" · ");
// The first enabled app-only rule wins, in the same order as the compiled
// policy. Site and site+process rules may change individual connections.
export function appRule(rules: Rule[], path: string, platform?: string) {
  if (!path) return;
  return rules.find(
    (r) =>
      !r.disabled && !r.domain && !!r.app && appMatch(r.app, path, platform),
  );
}
// Keep the effective setting separate from the record that this row owns.
// A disabled or shadowed path rule can be edited, but must not mask a
// matching name rule. Never recycle the shared rule's ID for a path edit.
export function appSettings(rules: Rule[], path: string, platform?: string) {
  const active = appRule(rules, path, platform);
  const key = appKey(path, platform);
  const name = base(key);
  let r: Rule | undefined, shared: Rule | undefined;
  for (const rule of rules) {
    if (rule.domain || !rule.app) continue;
    const app = appKey(rule.app, platform);
    if (app === key) {
      if (!r || (r.disabled && !rule.disabled)) r = rule;
    } else if (
      app === name &&
      (!shared || (shared.disabled && !rule.disabled))
    ) {
      shared = rule;
    }
  }
  return { r, inherited: active !== r ? active : undefined, shared };
}
export function appDraft(path: string, own?: Rule, inherited?: Rule): Rule {
  if (own) return own;
  const draft = fresh("", path);
  return inherited
    ? {
        ...draft,
        action: inherited.action,
        target: inherited.target,
        backup: inherited.backup,
      }
    : draft;
}
export type Direction = "direct" | "proxy" | "unset" | "other";
export function ruleDirection(r?: Rule): Direction {
  if (!r || r.disabled) return "unset";
  if (r.action === "direct") return "direct";
  return r.action === "proxy" || r.action === "named" ? "proxy" : "other";
}
export function connectionDirection(c: Connection): Direction {
  const exit = c.chain?.[0]?.trim().toUpperCase();
  if (!exit) return "unset";
  if (exit === "DIRECT") return "direct";
  if (["REJECT", "REJECT-DROP", "PASS", "COMPATIBLE", "UNKNOWN"].includes(exit))
    return "other";
  return "proxy";
}
export function trafficDirections(list: Connection[]): Set<Direction> {
  return new Set<Direction>(
    list.length ? list.map(connectionDirection) : ["unset"],
  );
}
export function trafficLabel(list: Connection[]) {
  if (!list.length) return "暂无连接";
  const directions = trafficDirections(list);
  if (directions.has("direct") && directions.has("proxy")) return "直连 / 代理";
  if (directions.size > 1) return "多种去向";
  if (directions.has("direct")) return "直连";
  if (directions.has("proxy")) return "代理";
  return directions.has("other") ? "其他" : "未识别";
}
export const route = (c: Connection) =>
  c.bypass
    ? "绕过 Clash"
    : connectionDirection(c) === "direct"
      ? "经 Clash 直连"
      : c.chain?.[0] || "未知";
export function observed(list: Connection[]) {
  const names = [...new Set(list.map(route))];
  return !names.length
    ? "未观察到"
    : names.length === 1
      ? names[0]
      : "多条路径";
}
export const size = (bytes: number) => {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (bytes >= 1024 && i < 4) {
    bytes /= 1024;
    i++;
  }
  return (i ? bytes.toFixed(1) : bytes.toFixed(0)) + " " + units[i];
};
export function normalizeSite(input: string) {
  const s = input.trim();
  if (!s) return "";
  const u = new URL(s.includes("://") ? s : "https://" + s);
  if (
    !["http:", "https:"].includes(u.protocol) ||
    u.username ||
    u.password ||
    !u.hostname ||
    /^[\d.]+$/.test(u.hostname) ||
    u.hostname.includes(":")
  )
    throw Error("请填写网站域名或网页地址");
  return u.hostname.replace(/\.$/, "");
}
