import { Fragment, useMemo, useState } from "react";
import {
  ChevronRight,
  Ellipsis,
  Plus,
  RefreshCw,
  FolderOpen,
  ArrowUpRight,
} from "lucide-react";
import { useApp } from "./store";
import { rpc } from "./api";
import { FlowSummary, useTrafficFilter } from "./traffic";
import { AppProxy } from "./proxy";
import { GameHint } from "./games";
import { EdgePanel } from "./edgePanel";
import {
  appDraft,
  base,
  fresh,
  label,
  observed,
  trafficLabel,
  size,
  title,
  type Rule,
} from "./types";
import {
  applicationRows,
  groupRows,
  sortOptions,
  websiteRows,
  type Sort,
  type Row,
  type Bucket,
} from "./catalog";
import { GroupLine, GroupDetail, Identity } from "./groups";
import { siteSuggestion, siteMatches, siteQuery } from "./sites";

function usePreference<T extends string>(
  name: string,
  initial: T,
  allowed: string[],
) {
  const [value, setValue] = useState<T>(() => {
    try {
      const stored = localStorage.getItem(name);
      if (stored && allowed.includes(stored)) return stored as T;
    } catch {
      /* optional preference storage */
    }
    return initial;
  });
  return [
    value,
    (next: T) => {
      setValue(next);
      try {
        localStorage.setItem(name, next);
      } catch {
        /* keep the choice for this session */
      }
    },
  ] as const;
}
export function Manage({ sites }: { sites: boolean }) {
  const {
    state,
    apps,
    query,
    scan,
    loadingApps,
    confirm,
    edit,
    upsert,
    save,
    reconnect,
    remove,
    navigate,
  } = useApp();
  const [checked, mark] = useState<string[]>([]),
    [tab, setTab] = useState(0),
    [key, select] = useState(""),
    [limit, show] = useState(100);
  const [expanded, expand] = useState<string[]>([]);
  const [merge, setMerge] = usePreference<"on" | "off">(
    sites ? "groupSites" : "groupApps",
    "on",
    ["on", "off"],
  );
  const [sort, setSort] = usePreference<Sort>(
    "appSort",
    "smart",
    Object.keys(sortOptions),
  );
  const [estimate, setEstimate] = usePreference<"on" | "off">(
    "estimateInstallDate",
    "off",
    ["on", "off"],
  );
  const byDate = !sites && (sort === "newest" || sort === "oldest");
  const estimates = byDate && estimate === "on";
  const edgeTab = sites && tab === 4;
  const tabs = sites
    ? ["已设规则", "打开的标签页", "最近联网域名", "联网中", "Edge 自动分流"]
    : ["全部应用", "运行中", "联网中", "已设规则", "已安装"];
  const rules = state.policy.rules;
  const q = query.trim().toLowerCase();
  const candidatesByTab = useMemo(
    () =>
      edgeTab
        ? []
        : sites
          ? websiteRows(state, tab, q)
          : applicationRows(state, apps, tab, q, estimates),
    [
      edgeTab,
      sites,
      tab,
      q,
      apps,
      rules,
      state.tabs,
      state.history,
      state.connections,
      state.platform,
      estimates,
    ],
  );
  const reset = () => {
    select("");
    mark([]);
    expand([]);
    show(100);
  };
  const traffic = useTrafficFilter(
    candidatesByTab,
    reset,
    sites ? "sites" : "apps",
  );
  const rows = traffic.filtered;
  const grouped = groupRows(rows, merge === "on", sites ? "smart" : sort);
  const pageGroups = grouped.slice(0, limit);
  const active =
    pageGroups.find(
      (g) => g.key === key || g.members.some((r) => r.key === key),
    ) || pageGroups[0];
  const activeMember = active?.members.find((r) => r.key === key);
  const row =
    active?.members.length === 1
      ? active.members[0]
      : active && expanded.includes(active.key)
        ? activeMember
        : undefined;
  const batch = sites && tab > 0;
  const candidates = batch
    ? rows.filter((r) => !r.r && !r.inherited).map((r) => r.domain)
    : [];
  function toggle(group: Bucket) {
    select(group.key);
    expand((before) =>
      before.includes(group.key)
        ? before.filter((k) => k !== group.key)
        : [...before, group.key],
    );
  }
  const selected = candidates.filter((h) => checked.includes(h));
  function addSelected(action: "proxy" | "direct") {
    const additions = selected.map((domain) => ({ ...fresh(domain), action }));
    if (additions.length)
      save({ ...state.policy, rules: [...state.policy.rules, ...additions] });
  }
  const draft = (x: Row) =>
    sites ? x.r || fresh(x.domain, x.app) : appDraft(x.app, x.r, x.inherited);
  const set = (item: Row, action: "proxy" | "direct") => {
    select(item.key);
    const apply = () =>
      upsert({
        ...(item.r || fresh(item.domain, item.app)),
        disabled: false,
        action,
        target: "",
      });
    if (!sites && base(item.app) === item.app) {
      confirm(
        "设置全部同名程序？",
        "未识别安装目录。此操作会影响所有名为 " + item.app + " 的程序。",
        "设置全部同名程序",
        apply,
      );
    } else apply();
  };
  function quick(x: Row, more = false) {
    return (
      <div className="segments">
        {(["proxy", "direct"] as const).map((v, i) => (
          <button
            key={v}
            aria-label={(x.domain || x.name) + (i ? "直连" : "代理")}
            aria-pressed={
              x.inherited
                ? x.inherited.action === v
                : !x.r?.disabled && x.r?.action === v
            }
            title={
              x.inherited
                ? sites
                  ? "继承自 " + x.inherited.domain + "，点击为当前域名单独设置"
                  : "继承自 " + x.inherited.app + "，点击仅设置当前路径"
                : undefined
            }
            onClick={(e) => {
              e.stopPropagation();
              set(x, v);
            }}
          >
            {i ? "直连" : "代理"}
          </button>
        ))}
        {more && (
          <button onClick={() => edit(draft(x))}>
            更多 <Ellipsis size={14} />
          </button>
        )}
      </div>
    );
  }
  const header = (
    <>
      <div className="heading">
        <h1>{sites ? "网站管理" : "应用管理"}</h1>
        <small>
          {edgeTab
            ? (state.edge?.sites.length ?? 0) + " 个域名"
            : rows.length + " 项"}
          {!edgeTab &&
            grouped.length < rows.length &&
            " · " + grouped.length + " 组"}
        </small>
        <div className="push flex">
          <button
            aria-pressed={merge === "on"}
            title={
              sites
                ? "按主域名折叠，保留单独的例外规则"
                : "按安装目录和程序名称归组，不修改规则"
            }
            onClick={() => {
              setMerge(merge === "on" ? "off" : "on");
              reset();
            }}
          >
            {sites ? "合并子域名" : "合并同类"}
          </button>
          {!sites && (
            <button aria-label="重新扫描" onClick={scan}>
              <RefreshCw size={16} />
            </button>
          )}
          <button
            className="primary"
            onClick={() =>
              edit(
                fresh(
                  sites ? " " : "",
                  edgeTab ? state.edge?.exe || "msedge.exe" : sites ? "" : " ",
                ),
              )
            }
          >
            <Plus size={17} />
            {sites ? "添加网站" : "添加应用"}
          </button>
        </div>
      </div>
      <div className="tabs">
        {tabs.map((x, i) => (
          <button
            aria-pressed={i === tab}
            key={x}
            onClick={() => {
              reset();
              setTab(i);
            }}
          >
            {x}
          </button>
        ))}
      </div>
    </>
  );
  if (edgeTab)
    return (
      <>
        {header}
        <EdgePanel merge={merge === "on"} />
      </>
    );
  return (
    <>
      {header}
      <div className="catalogBar">
        {traffic.controls}
        {!sites && (
          <select
            aria-label="应用排序"
            value={sort}
            onChange={(e) => {
              setSort(e.target.value as Sort);
              reset();
            }}
          >
            {Object.entries(sortOptions).map(([value, text]) => (
              <option key={value} value={value}>
                {text}
              </option>
            ))}
          </select>
        )}
      </div>
      {byDate && (
        <div className="flowHint dateHint">
          <span>日期未知的排在最后。系统登记日期可能随更新而改变。</span>
          {apps.some((a) => a.directoryCreatedMs) && (
            <label className="flex">
              <input
                type="checkbox"
                checked={estimate === "on"}
                onChange={(e) => {
                  setEstimate(e.target.checked ? "on" : "off");
                  reset();
                }}
              />
              缺失时用安装目录创建日估算
            </label>
          )}
        </div>
      )}
      {traffic.live && (
        <p className="flowHint">
          仅统计 Clash 观察到的连接。同一{sites ? "网站" : "应用"}
          可同时出现在直连和代理中。
        </p>
      )}
      {sites && tab === 1 && (
        <div className="note">
          已连接 {state.browsers} 个浏览器配置。请在扩展中允许读取标签页。
          <button className="link" onClick={() => navigate("设置")}>
            接入说明 <ArrowUpRight size={14} />
          </button>
        </div>
      )}
      {sites && tab === 2 && (
        <div className="note">
          仅列出内核观察到的域名，可能包含后台和无痕请求。
          {state.policy.historyPaused && "已暂停记录。"}
          {state.policy.history ? "本地历史已开启。" : "退出桌面界面时清空。"}
        </div>
      )}
      {batch && candidates.length > 0 && (
        <div className="flex selection">
          <label className="flex">
            <input
              type="checkbox"
              checked={selected.length === candidates.length}
              onChange={(e) => mark(e.target.checked ? candidates : [])}
            />
            全选未设置项
          </label>
          <small>已选 {selected.length}</small>
          <button
            className="push"
            disabled={!selected.length}
            onClick={() => addSelected("proxy")}
          >
            批量代理
          </button>
          <button
            disabled={!selected.length}
            onClick={() => addSelected("direct")}
          >
            批量直连
          </button>
        </div>
      )}
      <div className="split">
        <section className="list">
          <div className="gridRow header">
            <span>{sites ? "网站与域名" : "应用"}</span>
            <span>{sites ? "适用范围" : "状态"}</span>
            <span>规则策略</span>
            <span>{sites ? "实际连接" : "流量去向"}</span>
            <span />
          </div>
          {pageGroups.map((group) => {
            const multiple = group.members.length > 1;
            const open = expanded.includes(group.key);
            return (
              <Fragment key={group.key}>
                {multiple && (
                  <GroupLine
                    group={group}
                    open={open}
                    active={active === group && !row}
                    toggle={() => toggle(group)}
                  />
                )}
                {(!multiple || open) &&
                  group.members.map((x) => (
                    <div
                      key={x.key}
                      className={
                        "gridRow item " +
                        (multiple ? "nested " : "") +
                        (x.key === row?.key ? "selected" : "")
                      }
                      tabIndex={0}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" && e.target === e.currentTarget)
                          select(x.key);
                      }}
                      onClick={() => select(x.key)}
                    >
                      <div className="flex name" title={x.domain || x.app}>
                        {batch && !x.r && !x.inherited && (
                          <input
                            type="checkbox"
                            aria-label={"选择 " + x.domain}
                            checked={checked.includes(x.domain)}
                            onClick={(e) => e.stopPropagation()}
                            onChange={(e) =>
                              mark(
                                e.target.checked
                                  ? [...checked, x.domain]
                                  : checked.filter((h) => h !== x.domain),
                              )
                            }
                          />
                        )}
                        {!sites && (
                          <span className="avatar">
                            {x.name[0]?.toUpperCase()}
                          </span>
                        )}
                        <Identity
                          title={sites && multiple ? x.domain : x.name}
                          subtitle={
                            sites
                              ? multiple
                                ? x.r?.exact
                                  ? "仅此域名"
                                  : x.inherited
                                    ? "继承 " + x.inherited.domain
                                    : undefined
                                : x.domain
                              : sort === "newest" ||
                                  sort === "oldest" ||
                                  tab === 4
                                ? (x.estimated ? "估算 · " : "") +
                                  (x.installDate || "日期未知")
                                : x.inherited
                                  ? "继承 " + x.inherited.app
                                  : multiple
                                    ? base(x.app)
                                    : undefined
                          }
                        />
                      </div>
                      <span title={x.status}>{x.status}</span>
                      {x.inherited ||
                      !x.r ||
                      (!x.r.disabled &&
                        ["proxy", "direct"].includes(x.r.action)) ? (
                        quick(x)
                      ) : (
                        <button
                          className="link cut"
                          title={label(x.r)}
                          onClick={() => edit(x.r!)}
                        >
                          {label(x.r)} ⌄
                        </button>
                      )}
                      <span title={observed(x.list)}>
                        {sites ? observed(x.list) : trafficLabel(x.list)}
                      </span>
                      <ChevronRight size={15} />
                    </div>
                  ))}
              </Fragment>
            );
          })}
          {!rows.length && (
            <div className="empty">
              {!sites && loadingApps
                ? "正在识别本机应用…"
                : q || traffic.filter !== "all"
                  ? "没有匹配项"
                  : sites
                    ? [
                        "添加网站，为域名指定策略",
                        "暂未收到标签页",
                        "暂无联网域名",
                        "暂无活动网站",
                      ][tab]
                    : "没有符合条件的应用"}
            </div>
          )}
          {grouped.length > limit && (
            <button onClick={() => show(limit + 100)}>显示更多</button>
          )}
        </section>
        {active && !row && (
          <GroupDetail
            group={active}
            pick={(member) => {
              select(member.key);
              if (!expanded.includes(active.key))
                expand([...expanded, active.key]);
            }}
          />
        )}
        {row && (
          <aside className="panel detail">
            <h2>{row.name}</h2>
            {sites && row.domain !== row.name && (
              <p className="domainName">{row.domain}</p>
            )}
            <p className="path">
              {sites
                ? row.r?.exact
                  ? "仅当前域名"
                  : "网站规则 · 包含子域名"
                : row.app}
            </p>
            <hr />
            <p>切换策略</p>
            {quick(row, true)}
            <dl>
              <dt>当前设置</dt>
              <dd title={sites ? row.inherited?.domain : row.inherited?.app}>
                {row.inherited
                  ? "继承 · " + label(row.inherited)
                  : label(row.r)}
              </dd>
              <dt>{sites ? "生效范围" : "运行状态"}</dt>
              <dd>{row.status}</dd>
              {!sites && (
                <>
                  <dt>{row.estimated ? "安装日期（估算）" : "安装日期"}</dt>
                  <dd>{row.installDate || "未知"}</dd>
                </>
              )}
              <dt>实际连接</dt>
              <dd>{sites ? observed(row.list) : trafficLabel(row.list)}</dd>
              <dt>{sites ? "子域名规则" : "活动连接下载量"}</dt>
              <dd>
                {sites
                  ? rules.filter((r) => r.domain.endsWith("." + row.domain))
                      .length + " 条"
                  : size(row.list.reduce((s, c) => s + c.download, 0))}
              </dd>
            </dl>
            {!sites && row.shared && (
              <p className="muted">
                {row.inherited
                  ? "当前继承同名规则。更改只影响此路径。"
                  : "同名规则另行保留。"}
                <button className="link" onClick={() => edit(row.shared!)}>
                  编辑全部同名程序的规则
                </button>
              </p>
            )}
            {!sites && <GameHint app={row.app} />}
            {!sites && <FlowSummary app={row.app} list={row.list} />}
            {!sites &&
              state.platform === "windows" &&
              !row.inherited &&
              row.r &&
              !row.r.disabled &&
              ["proxy", "named"].includes(row.r.action) && (
                <AppProxy rule={row.r} key={row.r.id} />
              )}
            <hr />
            <div className="two">
              <button
                disabled={
                  !row.r || !!row.inherited || !state.applied || row.r.disabled
                }
                onClick={() => row.r && reconnect(row.r)}
              >
                立即重连
              </button>
              <button onClick={() => edit(draft(row))}>高级设置 ›</button>
            </div>
            {row.r && (
              <button className="link subtle" onClick={() => remove(row.r!)}>
                {!sites && row.r.app === base(row.r.app)
                  ? "取消全部同名程序的设置"
                  : "取消设置"}
              </button>
            )}
          </aside>
        )}
      </div>
    </>
  );
}
export function Editor({ initial }: { initial: Rule }) {
  const { state, apps, edit, upsert, remove, say } = useApp();
  const [r, set] = useState({
      ...initial,
      domain: initial.domain.trim(),
      app: initial.app.trim(),
    }),
    [site, choose] = useState(initial.domain !== "" || !initial.app);
  const suggestion = site ? siteSuggestion(r.domain) : undefined;
  const exists = state.policy.rules.some((x) => x.id === r.id);
  const patch = (p: Partial<Rule>) => set({ ...r, ...p });
  const pick = async () => {
    try {
      const path = await rpc<string | null>("pick");
      if (path) patch({ app: path });
    } catch (e) {
      say(e);
    }
  };
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        if (!site && !r.app.trim()) return say("请选择应用");
        if (site && !r.domain.trim()) return say("请输入网站");
        upsert(
          {
            ...r,
            domain: site ? r.domain : "",
            exact: site && r.exact,
            gamePorts: !site && r.app === initial.app && !!r.gamePorts,
            acceleratorBypass:
              !site &&
              r.app === initial.app &&
              r.action === "direct" &&
              !!r.acceleratorBypass,
            gameMode:
              !site && r.app === initial.app && r.action === "direct"
                ? r.gameMode
                : undefined,
            accelerator:
              !site && r.app === initial.app && r.action === "direct"
                ? r.accelerator || ""
                : "",
          },
          true,
        );
      }}
    >
      <h2>{exists ? "编辑规则" : "添加规则"}</h2>
      <div className="tabs">
        {["网站", "应用"].map((x, i) => (
          <button
            type="button"
            key={x}
            aria-pressed={site === (i === 0)}
            onClick={() => choose(!i)}
          >
            {x}
          </button>
        ))}
      </div>
      {site && (
        <>
          <label>
            域名或网址
            <input
              autoFocus
              required
              value={r.domain}
              placeholder="github.com"
              onChange={(e) => patch({ domain: e.target.value })}
            />
          </label>
          {suggestion && (
            <button
              type="button"
              className="link siteSuggestion"
              onClick={() => patch({ domain: suggestion.host, exact: false })}
            >
              使用{" "}
              {suggestion.title === suggestion.host
                ? suggestion.host
                : suggestion.title + " · " + suggestion.host}{" "}
              及所有子域名
            </button>
          )}
          <label className="check">
            <input
              type="checkbox"
              checked={!r.exact}
              onChange={(e) => patch({ exact: !e.target.checked })}
            />
            包含所有子域名
          </label>
        </>
      )}
      <label>
        {site ? "限定应用（留空对所有应用生效）" : "应用名称或完整路径"}
        <span className="flex">
          <input
            list="appPaths"
            value={r.app}
            placeholder={site ? "所有应用" : "chrome.exe"}
            onChange={(e) => patch({ app: e.target.value })}
          />
          <button type="button" onClick={pick} title="选择程序文件">
            <FolderOpen size={16} />
          </button>
        </span>
      </label>
      {r.app.trim() && base(r.app.trim()) === r.app.trim() && (
        <p className="muted">
          按名称匹配全部同名程序。只设置一个安装目录时请选择完整路径。
        </p>
      )}
      <datalist id="appPaths">
        {apps.map((a) => (
          <option key={a.path} value={a.path}>
            {a.name}
          </option>
        ))}
      </datalist>
      {!site &&
        r.app === initial.app &&
        !(r.gameMode === "direct" && r.action === "direct") &&
        (initial.gamePorts ||
          state.accelerators?.some(
            (p) =>
              !p.ambiguous &&
              p.games.some((g) => g.app === r.app && g.ports.length > 0),
          )) && (
          <label
            className="check"
            title="根据当前加速会话生成临时规则。切换会重载 Clash，仅处理指定加速进程的节点端口。"
          >
            <input
              type="checkbox"
              checked={!!r.gamePorts}
              onChange={(e) => patch({ gamePorts: e.target.checked })}
            />
            让加速端口跟随游戏规则（重载 Clash）
          </label>
        )}
      <label>
        分流策略
        <select
          value={r.action}
          onChange={(e) => patch({ action: e.target.value as Rule["action"] })}
        >
          <option value="proxy">
            默认代理
            {state.policy.defaultProxy ? " · " + state.policy.defaultProxy : ""}
          </option>
          <option value="direct">直连</option>
          <option value="follow">跟随 Clash，跳过后续 Winarter 规则</option>
          <option value="named">指定策略组或节点</option>
          <option value="block">阻断</option>
        </select>
      </label>
      {r.action === "named" && (
        <label>
          策略组或节点
          <input
            required
            list="targets"
            value={r.target}
            onChange={(e) => patch({ target: e.target.value })}
          />
        </label>
      )}
      {["proxy", "named"].includes(r.action) && (
        <label>
          备用策略
          <input
            list="targets"
            placeholder={r.action === "named" ? "默认代理" : "使用最终回退方式"}
            value={r.backup}
            onChange={(e) => patch({ backup: e.target.value })}
          />
        </label>
      )}
      <label className="check">
        <input
          type="checkbox"
          checked={!r.disabled}
          onChange={(e) => patch({ disabled: !e.target.checked })}
        />
        启用此规则
      </label>
      <div className="actions">
        {exists && (
          <button type="button" onClick={() => remove(initial)}>
            取消设置
          </button>
        )}
        <button type="button" className="push" onClick={() => edit(null)}>
          返回
        </button>
        <button className="primary" type="submit">
          {state.linked && state.online ? "保存并应用" : "保存到本地"}
        </button>
      </div>
    </form>
  );
}
export function RuleList() {
  const { state, edit, query, save, tell, run } = useApp(),
    p = state.policy;
  const [app, setApp] = useState(""),
    [domain, setDomain] = useState(""),
    [test, setTest] = useState<{
      rules: Rule[];
      host: string;
      rev: number;
    } | null>(null),
    [drag, dragging] = useState<{
      from: number;
      to: number;
      rev: number;
    } | null>(null);
  const move = (from: number, to: number) => {
    if (from === to || from < 0 || to < 0 || to >= p.rules.length) return;
    const rules = [...p.rules];
    rules.splice(to, 0, ...rules.splice(from, 1));
    save({ ...p, manual: true, rules });
  };
  return (
    <>
      <div className="heading">
        <h1>规则管理</h1>
        <button
          className="push"
          onClick={() =>
            run(async () => tell("已导出 " + (await rpc<string>("exportFile"))))
          }
        >
          导出 YAML
        </button>
        <button className="primary" onClick={() => edit(fresh())}>
          <Plus size={16} />
          添加规则
        </button>
      </div>
      <div className="flex wrap toolbar">
        <select
          aria-label="排序方式"
          value={p.manual ? "manual" : p.appsFirst ? "app" : "site"}
          onChange={(e) =>
            save({
              ...p,
              manual: e.target.value === "manual",
              appsFirst: e.target.value === "app",
            })
          }
        >
          <option value="site">自动排序 · 网站优先</option>
          <option value="app">自动排序 · 应用优先</option>
          <option value="manual">自定义顺序</option>
        </select>
        <small>
          {p.manual
            ? "从上到下匹配，拖拽调整顺序"
            : "限定应用的网站规则优先于该应用的通用规则，拖拽可自定义顺序"}
        </small>
        {!!state.conflicts.length && (
          <button className="push" onClick={() => save(p, true)}>
            一键修复 {state.conflicts.length} 处冲突
          </button>
        )}
      </div>
      {state.warnings.map((s, i) => (
        <div className="note" key={i}>
          {s}
        </div>
      ))}
      <div className="split">
        <section>
          {p.rules.map((r, i) => {
            if (
              !title(r).toLowerCase().includes(query.toLowerCase()) &&
              !(r.domain && siteMatches(r.domain, siteQuery(query)))
            )
              return null;
            const conflict = state.conflicts.find((c) => c.index === i);
            return (
              <div
                className={
                  "ruleItem flex" +
                  (drag && drag.to === i && drag.from !== i
                    ? drag.from < i
                      ? " insertAfter"
                      : " insertBefore"
                    : "")
                }
                key={r.id}
                draggable={!query}
                onDragStart={(e) => {
                  e.dataTransfer.effectAllowed = "move";
                  e.dataTransfer.setData("application/x-winarter-rule", r.id);
                  dragging({ from: i, to: i, rev: state.rev });
                }}
                onDragOver={(e) => {
                  if (!drag || query) return;
                  e.preventDefault();
                  e.dataTransfer.dropEffect = "move";
                  if (drag.to !== i) dragging({ ...drag, to: i });
                }}
                onDrop={(e) => {
                  e.preventDefault();
                  dragging(null);
                  if (!drag || query) return;
                  if (drag.rev !== state.rev) {
                    tell("规则已更新，请重新拖拽");
                    return;
                  }
                  move(drag.from, i);
                }}
                onDragEnd={() => dragging(null)}
              >
                <span className="muted">⠿ {i + 1}</span>
                <button className="text ruleName" onClick={() => edit(r)}>
                  {title(r)}
                  {conflict && <small>被第 {conflict.by + 1} 条覆盖</small>}
                </button>
                <span className="cut">{label(r)}</span>
                <button
                  aria-label="上移"
                  disabled={i === 0 || !!query}
                  onClick={() => move(i, i - 1)}
                >
                  ↑
                </button>
                <button
                  aria-label="下移"
                  disabled={i === p.rules.length - 1 || !!query}
                  onClick={() => move(i, i + 1)}
                >
                  ↓
                </button>
              </div>
            );
          })}
          {!p.rules.length && (
            <div className="empty">
              添加应用或网站后，可在这里检查匹配顺序。
            </div>
          )}
        </section>
        <aside className="panel detail">
          <h2>匹配测试</h2>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              run(async () => {
                const v = await rpc<{ rules: Rule[]; host: string }>("test", {
                  app,
                  domain,
                });
                setTest({ ...v, rev: state.rev });
              });
            }}
          >
            <label>
              应用
              <input
                placeholder="chrome.exe 或程序完整路径"
                value={app}
                onChange={(e) => {
                  setApp(e.target.value);
                  setTest(null);
                }}
              />
            </label>
            <label>
              网址
              <input
                placeholder="github.com"
                value={domain}
                onChange={(e) => {
                  setDomain(e.target.value);
                  setTest(null);
                }}
              />
            </label>
            <button className="primary wide" disabled={!app && !domain}>
              预测匹配结果
            </button>
          </form>
          {test && test.rev === state.rev && (
            <>
              <hr />
              <h3>{test.rules.length ? label(test.rules[0]) : "交给 Clash"}</h3>
              {test.rules.map((r, i) => (
                <p className="path" key={r.id}>
                  {i ? "优先级较低" : "命中"} ·{" "}
                  {r.automatic
                    ? "Edge 自动分流"
                    : "#" + (p.rules.findIndex((x) => x.id === r.id) + 1)}{" "}
                  {title(r)}
                </p>
              ))}
            </>
          )}
          <p className="muted">
            只预测本地规则，实际出口请在网络监控中查看。按路径设置的应用需输入完整路径。
          </p>
        </aside>
      </div>
    </>
  );
}
