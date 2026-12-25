import { siteRoot, siteMatches, siteQuery } from "./sites";
import {
  connectionDirection,
  eq,
  fresh,
  type Connection,
  type EdgeSite,
  type State,
  type Rule,
} from "./types";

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
  state: Pick<State, "edge" | "connections">,
  search: string,
  filter: EdgeFilter,
  tabsOnly: boolean,
  merge: boolean,
) {
  const flows = new Map<string, Connection[]>();
  const key = (domain: string, app: string) =>
    JSON.stringify([domain, app.toLowerCase()]);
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
export function edgeOwn(rules: Rule[], item: EdgeSite) {
  return rules.find(
    (r) => !r.disabled && eq(r.app, item.app) && r.domain === item.domain,
  );
}
export function edgeOverride(
  rules: Rule[],
  item: EdgeSite,
  action: "direct" | "proxy",
) {
  const own = edgeOwn(rules, item);
  const matched = item.ruleId && rules.find((r) => r.id === item.ruleId);
  const rule = own ?? {
    ...fresh(item.domain, item.app),
    exact: !!matched && matched.exact,
  };
  return { ...rule, action, disabled: false, target: "", backup: "" };
}
