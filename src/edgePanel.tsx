import { useState } from "react";
import {
  AppWindow,
  ArrowUpRight,
  ChevronRight,
  Globe,
  Network,
} from "lucide-react";
import {
  edgeGroups,
  edgeOverride,
  edgeOwn,
  type EdgeFilter,
  type EdgeItem,
} from "./edge";
import { useApp } from "./store";
import { siteName } from "./sites";
import { trafficLabel, observed, fresh } from "./types";

const filters = { all: "全部", direct: "直连", proxy: "代理", other: "其他" };
const actions = {
  direct: "直连",
  proxy: "代理",
  named: "指定代理",
  follow: "由订阅决定",
  block: "阻断",
};
const reasons = {
  site: "网站规则",
  app: "应用规则",
  automatic: "内置域名",
  subscription: "原订阅",
};

function decision(item: EdgeItem) {
  return item.action === "follow" && item.flows.length
    ? trafficLabel(item.flows)
    : actions[item.action];
}

export function EdgePanel({ merge }: { merge: boolean }) {
  const { state, query, save, busy, navigate } = useApp();
  const { edge, policy } = state;
  const [filter, filterBy] = useState<EdgeFilter>("all");
  const [tabsOnly, showTabs] = useState(false);
  const [selected, select] = useState("");
  const [limit, show] = useState(100);
  const groups = edgeGroups(state, query, filter, tabsOnly, merge);
  const visible = groups.slice(0, limit);
  const active =
    visible.find((g) => g.members.some((m) => m.key === selected)) ??
    visible[0];
  const item =
    active?.members.find((m) => m.key === selected) ?? active?.members[0];
  const tabs = edge?.sites.filter((s) => s.tab).length ?? 0;
  const enabled = !!policy.edgeAuto;
  const needsDefault = state.linked && !enabled && !policy.defaultProxy;
  const status = !state.linked
    ? "本地预览"
    : !state.applied || state.pendingSync
      ? "等待 Clash 加载"
      : state.processOff
        ? "请开启进程匹配"
        : enabled
          ? "已启用"
          : "仅检测";
  return (
    <>
      <section className="panel edgeIntro">
        <div>
          <div className="flex wrap">
            <Globe size={19} />
            <strong>Edge 自动分流</strong>
            <span className="chip">{status}</span>
          </div>
          <p className="muted">
            {needsDefault
              ? "先在设置中选择默认代理，再开启自动分流。"
              : !enabled
                ? "当前按原有规则分流。开启后，Winarter 会为 Edge 新连接自动选择直连或代理。"
                : policy.manual
                  ? "手动排序优先，未命中的网站再自动判断。"
                  : "先用已有规则，再匹配常用域名，其余交给 Clash 订阅。"}
          </p>
        </div>
        <button
          className={enabled ? "" : "primary"}
          disabled={busy || !edge || needsDefault}
          aria-pressed={enabled}
          aria-label={(enabled ? "关闭" : "开启") + " Edge 自动分流"}
          onClick={() => save({ ...policy, edgeAuto: !enabled })}
        >
          {enabled ? "关闭自动分流" : "开启自动分流"}
        </button>
      </section>
      <div className="trafficFilters edgeFilters">
        {(Object.keys(filters) as EdgeFilter[]).map((key) => (
          <button
            key={key}
            aria-label={"Edge 筛选" + filters[key]}
            aria-pressed={filter === key}
            onClick={() => {
              filterBy(key);
              show(100);
            }}
          >
            {filters[key]}
          </button>
        ))}
        <button
          className="push"
          aria-pressed={tabsOnly}
          disabled={!edge?.granted && !tabsOnly}
          onClick={() => {
            showTabs(!tabsOnly);
            show(100);
          }}
        >
          <AppWindow size={15} />
          只看标签页{edge?.granted ? " · " + tabs : ""}
        </button>
      </div>
      <div className="flowHint flex wrap">
        <span>
          {edge?.granted
            ? "标签页来自已授权的扩展。仅联网的域名也可能是网页资源。"
            : edge?.profiles
              ? "扩展已连接。允许读取标签页后可区分打开的网页。"
              : "当前按 Edge 联网域名识别，可能包含后台请求。接入扩展后可区分标签页。"}
        </span>
        {!edge?.granted && (
          <button className="link" onClick={() => navigate("设置")}>
            接入说明 <ArrowUpRight size={14} />
          </button>
        )}
      </div>
      <div className="split edgeSplit">
        <section className="list edgeList">
          <div className="edgeGrid header">
            <span>网站与域名</span>
            <span>来源</span>
            <span>分流判断</span>
            <span>实际连接</span>
            <span />
          </div>
          {visible.map((group) => {
            const first = group.members[0];
            const mixed = new Set(group.members.map(decision)).size > 1;
            const summary = group.members.flatMap((m) => m.flows);
            const name = siteName(first.domain, group.root);
            const tab = group.members.some((m) => m.tab);
            const count = group.members.length;
            return (
              <button
                key={group.key}
                className={
                  "edgeItem edgeGrid item" +
                  (group === active ? " selected" : "")
                }
                onClick={() => select(first.key)}
                title={first.domain + " · " + first.app}
              >
                <span className="edgeName">
                  {tab ? <AppWindow size={18} /> : <Network size={17} />}
                  <span>
                    <b>{name}</b>
                    <small>
                      {count > 1
                        ? group.root + " · " + count + " 个域名"
                        : first.domain !== name
                          ? first.domain
                          : "1 个域名"}
                    </small>
                  </span>
                </span>
                <span>{tab ? "标签页" : "仅联网"}</span>
                <span>{mixed ? "多种策略" : decision(first)}</span>
                <span className="muted">{trafficLabel(summary)}</span>
                <ChevronRight size={14} />
              </button>
            );
          })}
          {!groups.length && (
            <div className="empty">
              {query || tabsOnly || filter !== "all"
                ? "没有匹配的 Edge 网站"
                : "等待 Edge 新连接或扩展上报标签页"}
            </div>
          )}
          {limit < groups.length && (
            <button onClick={() => show(limit + 100)}>显示更多</button>
          )}
        </section>
        {item && (
          <EdgeDetail item={item} members={active.members} select={select} />
        )}
      </div>
    </>
  );
}
function EdgeDetail({
  item,
  members,
  select,
}: {
  item: EdgeItem;
  members: EdgeItem[];
  select: (key: string) => void;
}) {
  const { state, edit, remove, save, busy } = useApp();
  const { policy } = state;
  const own = edgeOwn(policy.rules, item, state.platform);
  const hit = policy.rules.find((r) => r.id === item.ruleId);
  function set(action: "direct" | "proxy") {
    const next = edgeOverride(policy.rules, item, action, state.platform);
    const rules = own
      ? policy.rules.map((r) => (r.id === own.id ? next : r))
      : [next, ...policy.rules];
    save({ ...policy, rules });
  }
  return (
    <aside className="panel detail edgeDetail">
      <h2>{siteName(item.domain)}</h2>
      {members.length > 1 ? (
        <select
          className="wide"
          aria-label="Edge 当前域名"
          value={item.key}
          onChange={(event) => select(event.target.value)}
        >
          {members.map((m) => (
            <option key={m.key} value={m.key}>
              {m.domain}
            </option>
          ))}
        </select>
      ) : (
        <p className="path">{item.domain}</p>
      )}
      <dl>
        <dt>分流判断</dt>
        <dd>{actions[item.action]}</dd>
        <dt>判断依据</dt>
        <dd>
          {reasons[item.source]}
          {item.fallback ? " · 备用策略" : ""}
        </dd>
        {hit?.domain && (
          <>
            <dt>命中域名</dt>
            <dd>{hit.domain}</dd>
          </>
        )}
        <dt>实际连接</dt>
        <dd>{trafficLabel(item.flows)}</dd>
        {item.flows.length > 0 && (
          <>
            <dt>当前路径</dt>
            <dd>{observed(item.flows)}</dd>
          </>
        )}
      </dl>
      <hr />
      <p>仅在 Edge 设置此域名</p>
      <p className="path">
        {item.app === state.edge?.exe
          ? "未确认安装目录，按同名 Edge 进程匹配。"
          : item.app}
      </p>
      <div className="segments">
        {(["direct", "proxy"] as const).map((action) => (
          <button
            key={action}
            aria-label={"仅在 Edge " + actions[action]}
            disabled={busy}
            aria-pressed={own?.action === action}
            onClick={() => set(action)}
          >
            {actions[action]}
          </button>
        ))}
      </div>
      <p className="muted">
        只影响新连接。{own?.exact ? "仅匹配当前域名。" : "默认包含它的子域名。"}
      </p>
      <button
        className="wide"
        onClick={() => edit(own ?? fresh(item.domain, item.app))}
      >
        高级设置
      </button>
      {own && (
        <button className="link subtle" onClick={() => remove(own)}>
          取消这条例外
        </button>
      )}
    </aside>
  );
}
