import {
  appMatch,
  appKey,
  appSettings,
  base,
  eq,
  hostMatch,
  flowApp,
  type AppInfo,
  type Rule,
  type Connection,
  type State,
} from "./types";
import { siteMatches, siteName, siteQuery, siteRoot } from "./sites";

export type Row = {
  key: string;
  name: string;
  status: string;
  app: string;
  domain: string;
  r?: Rule;
  inherited?: Rule;
  shared?: Rule;
  list: Connection[];
  installDate?: string;
  estimated?: boolean;
  family?: string;
  familyName?: string;
};
export type Bucket = {
  key: string;
  name: string;
  root: string;
  members: Row[];
  date?: string;
  estimated?: boolean;
};
export const sortOptions = {
  smart: "智能排序",
  newest: "安装日期 · 从新到旧",
  oldest: "安装日期 · 从旧到新",
  name: "按名称排序",
};
export type Sort = keyof typeof sortOptions;

type Data = Pick<
  State,
  "policy" | "tabs" | "history" | "connections" | "platform"
>;

export function siteIndex(rules: Rule[], platform?: string) {
  const web = rules.filter((r) => r.domain);
  const byDomain = new Map<string, Rule[]>();
  const priorities = new Map<Rule, number>();
  web.forEach((r, i) => {
    priorities.set(r, i);
    const rules = byDomain.get(r.domain) || [];
    rules.push(r);
    byDomain.set(r.domain, rules);
  });
  // Limit matching to DNS ancestors, preserving manual as well as auto order.
  const candidates = new Map<string, Rule[]>();
  function ancestors(h: string) {
    let list = candidates.get(h);
    if (!list) {
      list = h
        .split(".")
        .flatMap((_, i, parts) => byDomain.get(parts.slice(i).join(".")) || [])
        .filter((r) => !r.disabled && hostMatch(r, h))
        .sort((a, b) => priorities.get(a)! - priorities.get(b)!);
      candidates.set(h, list);
    }
    return list;
  }
  function match(host: string, app = "") {
    return ancestors(host).find((r) => appMatch(r.app, app, platform));
  }
  function own(host: string, app = "") {
    const rules = byDomain.get(host) || [];
    return (
      rules.find((r) => eq(r.app, app, platform) && !r.disabled) ||
      rules.find((r) => eq(r.app, app, platform))
    );
  }
  return { web, match, own };
}

export function websiteRows(state: Data, tab: number, input: string): Row[] {
  const query = siteQuery(input);
  const { web, match, own } = siteIndex(state.policy.rules, state.platform);
  const flows = new Map<string, Connection[]>();
  const observed = new Map<string, Rule | undefined>();
  for (const c of state.connections) {
    if (!c.host) continue;
    const rule = tab === 0 || tab === 3 ? match(c.host, c.app) : undefined;
    // On the live tab the same host can have a browser exception and a
    // different policy for everyone else. Never turn a scoped action global.
    const key =
      tab === 0
        ? rule?.id
        : tab === 3 && rule?.app
          ? JSON.stringify([c.host, rule.id])
          : c.host;
    if (!key) continue;
    if (tab === 3) observed.set(key, rule);
    const list = flows.get(key) || [];
    list.push(c);
    flows.set(key, list);
  }
  const result: Row[] = [];
  function build(
    h: string,
    r?: Rule,
    inherited?: Rule,
    key = tab === 0 && r ? r.id : h,
  ) {
    const root = siteRoot(h);
    const app = inherited?.app || r?.app || "";
    if (!siteMatches(h, query, root) && !app.toLowerCase().includes(query))
      return;
    result.push({
      key,
      name: siteName(h, root),
      family: root,
      familyName: siteName(root, root),
      status: app ? base(app) : "所有应用",
      app,
      domain: h,
      r,
      inherited,
      list: flows.get(key) || [],
    });
  }
  if (tab === 0) {
    for (const r of web) build(r.domain, r);
    result.sort(
      (a, b) =>
        a.family!.localeCompare(b.family!) ||
        Number(a.domain !== a.family) - Number(b.domain !== b.family) ||
        a.domain.localeCompare(b.domain),
    );
  } else if (tab === 3) {
    for (const [key, rule] of observed) {
      const host = flows.get(key)![0].host;
      const current = rule?.domain === host ? rule : own(host, rule?.app);
      build(host, current, rule !== current ? rule : undefined, key);
    }
  } else {
    const source = tab === 1 ? state.tabs : state.history;
    for (const h of new Set(source)) {
      if (!h) continue;
      const winner = match(h);
      const current = own(h);
      build(h, current, winner !== current ? winner : undefined);
    }
  }
  return result;
}

const dirname = (path: string) =>
  path.slice(0, Math.max(0, path.lastIndexOf("/")));
const productFolder = (folder: string) =>
  folder.replace(/\/(?:app-|v)?\d+(?:\.\d+){1,4}(?:-[\w.]+)?$/i, "");
function safeRoot(path: string) {
  if (!path || /(?:^|\/)\.{1,2}(?:\/|$)/.test(path)) return false;
  if (
    /^[a-z]:\/windows(?:\/|$)|^\/(?:usr|bin|sbin|lib|system)(?:\/|$)/.test(path)
  )
    return false;
  if (!/^([a-z]:)?\/.+/.test(path)) return false;
  return (
    !/^(?:[a-z]:)?\/(?:users(?:\/[^/]+)?|program files(?: \(x86\))?|programdata|programs|applications|opt|home(?:\/[^/]+)?)$/.test(
      path,
    ) &&
    !/\/(?:desktop|downloads|temp|appdata|local|roaming|packages|windowsapps|common files|programs|bin|tools|apps|software|program files|应用|软件|桌面)$/.test(
      path,
    )
  );
}
function stem(path: string) {
  return base(path)
    .replace(/\.exe$/i, "")
    .replace(
      /[\s._-]*(?:service|helper|agent|updater?|launcher|renderer|crashpad_handler|crashreporter|webhelper|daemon|server|broker|tray|host)(?:64|32)?$/i,
      "",
    )
    .replace(/[\s._-]/g, "");
}
function directoryDate(app: AppInfo) {
  if (!app.directoryCreatedMs) return;
  const d = new Date(app.directoryCreatedMs);
  if (
    !Number.isFinite(d.getTime()) ||
    d.getFullYear() < 1970 ||
    d.getTime() > Date.now()
  )
    return;
  return (
    d.getFullYear() +
    "-" +
    String(d.getMonth() + 1).padStart(2, "0") +
    "-" +
    String(d.getDate()).padStart(2, "0")
  );
}
function identity(apps: AppInfo[], estimates: boolean, platform?: string) {
  const fold = (path: string) =>
    appKey(path, platform).replace(/\\/g, "/").replace(/\/+$/, "");
  // Folder ownership is a display hint only. Never merge rules by executable
  // name across independent installs, or assume a generic runtime has one owner.
  const owners = new Map<string, AppInfo | null>();
  const productNames = new Map<string, string>();
  for (const a of apps) {
    const path = fold(a.path);
    const folder = productFolder(dirname(path));
    const explicit = fold(a.installRoot || "");
    const root =
      explicit && path.startsWith(explicit + "/") ? explicit : folder;
    if (!safeRoot(root)) continue;
    const id = stem(path);
    if (
      id.length >= 3 &&
      (!productNames.has(folder + "|" + id) ||
        base(path).replace(/\.exe$/, "") === id)
    )
      productNames.set(folder + "|" + id, a.name.replace(/\.exe$/i, ""));
    if (!a.installed) continue;
    const before = owners.get(root);
    if (before === undefined || (before && fold(before.path) === path))
      owners.set(root, a);
    else if (
      before &&
      (platform === "linux" || !eq(before.name, a.name, platform))
    )
      owners.set(root, null);
  }
  return (file: string) => {
    const path = fold(file);
    const folder = productFolder(dirname(path));
    if (
      !safeRoot(folder) ||
      /^(svchost|dllhost|rundll32|cmd|powershell|pwsh|javaw?|pythonw?|node|dotnet)(\.exe)?$/.test(
        base(path),
      )
    )
      return {};
    for (let p = folder; p; p = dirname(p)) {
      if (!owners.has(p)) continue;
      const owner = owners.get(p);
      if (!owner) break;
      const ownerPath = fold(owner.path);
      const sameProduct =
        stem(path).length >= 3 && stem(path) === stem(ownerPath);
      const declared = fold(owner.installRoot || "") === p;
      if (
        ownerPath === path ||
        declared ||
        sameProduct ||
        /(?:helper|service|updater?|launcher|crashpad_handler|webhelper|daemon|agent|tray|broker)(?:64|32)?(?:\.exe)?$/i.test(
          base(path),
        )
      ) {
        return {
          family: "product:" + p,
          familyName: owner.name.replace(/\.exe$/i, ""),
          installDate:
            owner.installDate || (estimates ? directoryDate(owner) : undefined),
          estimated: !owner.installDate && estimates && !!directoryDate(owner),
        };
      }
      break;
    }
    const id = folder + "|" + stem(path);
    const name = productNames.get(id);
    return name ? { family: "program:" + id, familyName: name } : {};
  };
}

export function applicationRows(
  state: Data,
  apps: AppInfo[],
  tab: number,
  input: string,
  estimates = false,
): Row[] {
  const q = input.trim().toLowerCase();
  const rules = state.policy.rules.filter((r) => r.app && !r.domain);
  const products = identity(apps, estimates, state.platform);
  const key = (s: string) => appKey(s, state.platform);
  const names = new Map<string, string>();
  const known = new Set<string>();
  for (const a of apps) {
    const n = key(base(a.path)),
      p = key(a.path);
    names.set(n, names.has(n) ? "" : p);
    known.add(p);
    known.add(n);
  }
  const groups = new Map<string, Connection[]>();
  for (const c of state.connections) {
    const owner = flowApp(c);
    if (!owner) continue;
    const k = names.get(key(owner)) || key(owner);
    const list = groups.get(k) || [];
    list.push(c);
    groups.set(k, list);
  }
  const rows: Row[] = [];
  function add(path: string, name: string, info?: AppInfo, rule?: Rule) {
    const props = products(path);
    if (
      ![name, path, props.familyName || ""].join(" ").toLowerCase().includes(q)
    )
      return;
    const list = groups.get(key(path)) || [];
    const { r, inherited, shared } = appSettings(rules, path, state.platform);
    const online = info?.online || !!list.length;
    if (
      (tab === 1 && !info?.running) ||
      (tab === 2 && !online) ||
      (tab === 3 && !r && !shared) ||
      (tab === 4 && !info?.installed)
    )
      return;
    rows.push({
      key: rule?.id || path,
      name: name.replace(/\.exe$/i, ""),
      status: info
        ? online
          ? "联网中"
          : info.running
            ? "运行中"
            : "未运行"
        : list.length
          ? "内核连接"
          : "未检测到",
      app: path,
      domain: "",
      r,
      inherited,
      shared,
      list,
      ...props,
      installDate: info?.installDate || props.installDate,
      estimated: !info?.installDate && props.estimated,
    });
  }
  for (const a of apps) add(a.path, a.name, a);
  const seen = new Set(apps.map((a) => key(a.path)));
  for (const [p, list] of groups) {
    if (seen.has(p)) continue;
    known.add(p);
    known.add(base(p));
    add(flowApp(list[0]), list[0].gameName || base(flowApp(list[0])));
  }
  for (const r of rules)
    if (!known.has(key(r.app))) {
      add(r.app, base(r.app), undefined, r);
      known.add(key(r.app));
    }
  return rows;
}

export function groupRows(
  items: Row[],
  merge: boolean,
  sort: Sort = "smart",
): Bucket[] {
  const buckets = new Map<string, Bucket>();
  for (const item of items) {
    const family = merge && item.family;
    const id = family ? "family:" + family : "item:" + item.key;
    const bucket = buckets.get(id) || {
      key: id,
      name: (family && item.familyName) || item.name,
      root: item.domain ? item.family || item.domain : "",
      members: [] as Row[],
      date: undefined,
    };
    bucket.members.push(item);
    if (item.installDate && (!bucket.date || item.installDate > bucket.date)) {
      bucket.date = item.installDate;
      bucket.estimated = item.estimated;
    }
    buckets.set(id, bucket);
  }
  const result = [...buckets.values()];
  for (const bucket of result) {
    if (bucket.members.length === 1) bucket.name = bucket.members[0].name;
    if (bucket.members.length > 1 && !bucket.root)
      bucket.members.sort(
        (a, b) =>
          Number(b.name === bucket.name) - Number(a.name === bucket.name),
      );
  }
  if (sort !== "smart")
    result.sort((a, b) => {
      if (sort !== "name") {
        if (!!a.date !== !!b.date) return a.date ? -1 : 1;
        if (a.date && b.date && a.date !== b.date)
          return (sort === "newest" ? -1 : 1) * a.date.localeCompare(b.date);
      }
      return (
        a.name.localeCompare(b.name, "zh-CN", { numeric: true }) ||
        a.key.localeCompare(b.key)
      );
    });
  return result;
}

// The group action only fills missing per-path rules. Existing explicit,
// process-name, disabled and exceptional rules are never replaced.
export function missingPaths(members: Row[]) {
  return [
    ...new Set(
      members
        .filter((x) => !x.r && !x.shared && !x.domain && /[\\/]/.test(x.app))
        .map((x) => x.app),
    ),
  ];
}
export function parentRule(rules: Rule[], root: string) {
  return (
    rules.find((r) => r.domain === root && !r.exact && !r.app && !r.disabled) ||
    rules.find((r) => r.domain === root && !r.exact && !r.app)
  );
}
