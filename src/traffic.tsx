import { useState } from "react";
import {
  type Connection,
  type Rule,
  type Direction,
  ruleDirection,
  trafficDirections,
  size,
  route,
  connectionDirection,
  flowApp,
} from "./types";
import { useApp } from "./store";

type Source = "rules" | "live" | "website";
type Filter = Direction | "all";
type Traffic = {
  r?: Rule;
  inherited?: Rule;
  website?: Rule;
  list: Connection[];
};

export function useTrafficFilter<T extends Traffic>(
  items: T[],
  reset: () => void,
  view: "sites" | "apps" | "monitor" = "apps",
) {
  const sites = view === "sites";
  const [source, setSource] = useState<Source>(
    view === "monitor" ? "live" : "rules",
  );
  const [filter, setFilter] = useState<Filter>("all");
  const live = source === "live";
  const counts = { all: items.length, direct: 0, proxy: 0, unset: 0, other: 0 };
  const filtered = items.filter((item) => {
    const values = live
      ? trafficDirections(item.list)
      : new Set([
          ruleDirection(
            source === "website" ? item.website : item.inherited || item.r,
          ),
        ]);
    for (const kind of values) counts[kind]++;
    return filter === "all" || values.has(filter);
  });
  const labels = {
    all: "全部",
    direct: "直连",
    proxy: "代理",
    unset: live ? "暂无去向" : "未设置",
    other: "其他",
  };
  const controls = (
    <div className="trafficFilters" role="group" aria-label="流量去向快查">
      <select
        aria-label="筛选依据"
        value={source}
        onChange={(e) => {
          setSource(e.target.value as Source);
          setFilter("all");
          reset();
        }}
      >
        <option value="rules">{sites ? "按网站规则" : "按应用规则"}</option>
        {view === "monitor" && <option value="website">按网站规则</option>}
        <option value="live">按实际去向</option>
      </select>
      {(Object.keys(labels) as Filter[]).map((value) =>
        value !== "other" || counts[value] || filter === value ? (
          <button
            key={value}
            aria-label={"筛选" + labels[value]}
            aria-pressed={value === filter}
            title={
              value === "unset"
                ? live
                  ? "暂无连接或内核未识别出口"
                  : sites || source === "website"
                    ? "没有启用或继承的网站规则，限定应用的例外仍可生效"
                    : "没有启用的应用规则，网站规则仍可生效"
                : value === "other"
                  ? live
                    ? "阻断或其他特殊出口"
                    : "跟随 Clash 或阻断"
                  : undefined
            }
            onClick={() => {
              setFilter(value);
              reset();
            }}
          >
            {labels[value]} <span>{counts[value]}</span>
          </button>
        ) : null,
      )}
    </div>
  );
  return { filtered, controls, live, filter };
}

export function FlowSummary({
  app,
  list,
}: {
  app: string;
  list: Connection[];
}) {
  const { navigate } = useApp();
  if (!list.length) return null;
  const total = (kind: Direction) =>
    list.filter((c) => connectionDirection(c) === kind).length;
  return (
    <div className="flowSummary">
      <div className="flex">
        <b>流量去向</b>
        <button
          className="link push"
          onClick={() =>
            navigate(
              "网络监控",
              list.map(flowApp).find((name) => !/[\\/]/.test(name)) || app,
            )
          }
        >
          查看 {list.length} 条 ›
        </button>
      </div>
      <p>
        直连 {total("direct")} · 代理 {total("proxy")}
        {total("other") + total("unset") > 0 &&
          " · 其他或未知 " + (total("other") + total("unset"))}
      </p>
      {[...list]
        .sort((a, b) => b.download + b.upload - a.download - a.upload)
        .slice(0, 3)
        .map((c) => (
          <div key={c.id} className="flowItem">
            <span title={c.host}>
              {c.gameApp
                ? c.network?.toUpperCase() +
                  " " +
                  c.destinationPort +
                  " · " +
                  c.accelerator
                : c.host || "域名未知"}
            </span>
            <small>{size(c.download + c.upload)}</small>
            <small title={c.chain?.join(" ← ")}>
              {connectionDirection(c) === "proxy" ? "代理 · " : ""}
              {route(c)}
            </small>
          </div>
        ))}
    </div>
  );
}
