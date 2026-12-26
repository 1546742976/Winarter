import { siteRoot, siteMatches, siteQuery } from "./sites";
import {
  connectionDirection,
  appKey,
  eq,
  fresh,
  type Connection,
  type EdgeSite,
  type EdgeUpdate,
  type State,
  type Rule,
} from "./types";

export function edgeConfirmed(status: EdgeUpdate | undefined, target: string) {
  return (
    !!status &&
    status.expected === target &&
    status.verified &&
    status.profiles > 0 &&
    status.confirmed === status.profiles &&
    [status.versions, status.workers].every(
      (v) => v.length === 1 && v[0] === target,
    )
  );
}

export function edgeUpdateText(status: EdgeUpdate | undefined, target: string) {
  if (!status?.profiles)
    return (
      "目标 " +
      target +
      " · 等待 Edge 扩展连接。请使用安装目录下的 chromium 文件夹。"
    );
  const live =
    "运行版本 " +
    (status.versions.join("、") || "未上报") +
    " · 后台脚本 " +
    (status.workers.join("、") || "未上报");
  return (
    live +
    (edgeConfirmed(status, target)
      ? " · 已核验 " + status.confirmed + "/" + status.profiles
      : " · 目标 " + target + " · 待核验")
  );
}

export type EdgeFilter = "all" | "direct" | "proxy" | "other";
export type EdgeItem = EdgeSite & {
  key: string;
  flows: Connection[];
};
export type EdgeGroup = { key: string; root: string; members: EdgeItem[] };

function include(item: EdgeItem, filter: EdgeFilter) {
  if (filter === "all") return true;
  if (item.action === "follow") {
    return item.flows.length
      ? item.flows.some((c) => {
          const direction = connectionDirection(c);
          return (
            direction === filter ||
            (filter === "other" && direction === "unset")
          );
        })
      : filter === "other";
  }
  if (item.action === "block") return filter === "other";
  return (item.action === "direct" ? "direct" : "proxy") === filter;
}

export function edgeGroups(
  state: Pick<State, "edge" | "connections" | "platform">,
  search: string,
  filter: EdgeFilter,
  tabsOnly: boolean,
  merge: boolean,
) {
  const flows = new Map<string, Connection[]>();
  const key = (domain: string, app: string) =>
    JSON.stringify([domain, appKey(app, state.platform)]);
  for (const c of state.connections) {
    if (!c.host || !c.app) continue;
    const id = key(c.host, c.app);
    const list = flows.get(id) ?? [];
    list.push(c);
    flows.set(id, list);
  }
  const groups = new Map<string, EdgeGroup>();
  const query = siteQuery(search);
  for (const entry of state.edge?.sites ?? []) {
    if (tabsOnly && !entry.tab) continue;
    const root = siteRoot(entry.domain);
    if (!siteMatches(entry.domain, query, root)) continue;
    const id = key(entry.domain, entry.app);
    const item = { ...entry, key: id, flows: flows.get(id) ?? [] };
    if (!include(item, filter)) continue;
    const family = merge ? key(root, entry.app) : id;
    const group = groups.get(family) ?? {
      key: family,
      root,
      members: [] as EdgeItem[],
    };
    group.members.push(item);
    groups.set(family, group);
  }
  for (const group of groups.values()) {
    group.members.sort(
      (a, b) =>
        Number(b.tab) - Number(a.tab) ||
        Number(b.domain === group.root) - Number(a.domain === group.root) ||
        a.domain.localeCompare(b.domain),
    );
  }
  return Array.from(groups.values()).sort(
    (a, b) =>
      Number(b.members[0].tab) - Number(a.members[0].tab) ||
      a.root.localeCompare(b.root),
  );
}

// A quick change belongs only to this installation and host. Never rewrite
// the Edge default, a parent domain or an all-applications rule in place.
export function edgeOwn(rules: Rule[], item: EdgeSite, platform?: string) {
  return rules.find(
    (r) =>
      !r.disabled && eq(r.app, item.app, platform) && r.domain === item.domain,
  );
}
export function edgeOverride(
  rules: Rule[],
  item: EdgeSite,
  action: "direct" | "proxy",
  platform?: string,
) {
  const rule = edgeOwn(rules, item, platform) ?? fresh(item.domain, item.app);
  return { ...rule, action, disabled: false, target: "", backup: "" };
}
