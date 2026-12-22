import { useMemo, useState } from "react";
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
import {
  appMatch,
  appRule,
  base,
  fresh,
  hostMatch,
  label,
  observed,
  trafficLabel,
  size,
  title,
  type Rule,
  type Connection,
} from "./types";
type Row = {
  key: string;
  name: string;
  status: string;
  app: string;
  domain: string;
  r?: Rule;
  inherited?: Rule;
  child?: boolean;
  list: Connection[];
};
export function Manage({ sites }: { sites: boolean }) {
  const {
    state,
    apps,
    query,
    scan,
    loadingApps,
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
  const tabs = sites
    ? ["已设规则", "打开的标签页", "最近联网域名"]
    : ["全部应用", "运行中", "联网中", "已设规则"];
  const q = query.trim().toLowerCase(),
    rules = state.policy.rules;
  const candidatesByTab = useMemo(() => {
    const result: Row[] = [];
    const groups = new Map<string, Connection[]>();
    // A process name without a path is only attributable when unambiguous.
    const paths = new Map<string, string>();
    for (const a of apps) {
      const name = base(a.path).toLowerCase();
      paths.set(name, paths.has(name) ? "" : a.path.toLowerCase());
    }
    for (const c of state.connections) {
      if (!c.app) continue;
      const k = paths.get(c.app.toLowerCase()) || c.app.toLowerCase();
      const v = groups.get(k) || [];
      v.push(c);
      groups.set(k, v);
    }
    if (sites) {
      const websites = rules.filter((r) => r.domain);
      const domains = new Set(websites.map((r) => r.domain));
      const build = (h: string, r?: Rule) => {
        if (!h.toLowerCase().includes(q) && !r?.app.toLowerCase().includes(q))
          return;
        const child = h
          .split(".")
          .some((_, i, a) => i > 0 && domains.has(a.slice(i).join(".")));
        const list = state.connections.filter(
          (c) => c.host === h && (!r || appMatch(r.app, c.app)),
        );
        result.push({
          key: tab === 0 && r ? r.id : h,
          name: h,
          status: r?.app ? base(r.app) : "所有应用",
          app: r?.app || "",
          domain: h,
          r,
          inherited: !r
            ? websites.find((x) => !x.app && !x.disabled && hostMatch(x, h))
            : undefined,
          child,
          list,
        });
      };
      if (tab === 0)
        websites
          .slice()
          .sort((a, b) =>
            a.domain
              .split(".")
              .reverse()
              .join(".")
              .localeCompare(b.domain.split(".").reverse().join(".")),
          )
          .forEach((r) => build(r.domain, r));
      else
        (tab === 1 ? state.tabs : state.history).forEach((h) =>
          build(
            h,
            websites.find((r) => r.domain === h && !r.app),
          ),
        );
    } else {
      const appRules = rules.filter((r) => !r.domain);
      const known = new Set(
        apps.flatMap((a) => [a.path.toLowerCase(), base(a.path).toLowerCase()]),
      );
      for (const a of apps) {
        const r =
          appRule(appRules, a.path) ||
          appRules.find((r) => appMatch(r.app, a.path));
        if (!(a.name + " " + a.path).toLowerCase().includes(q)) continue;
        const list = groups.get(a.path.toLowerCase()) || [];
        const online = a.online || list.length > 0;
        if (
          (tab === 1 && !a.running) ||
          (tab === 2 && !online) ||
          (tab === 3 && !r)
        )
          continue;
        result.push({
          key: a.path,
          name: a.name.replace(/\.exe$/i, ""),
          status: online ? "联网中" : a.running ? "运行中" : "未运行",
          app: a.path,
          domain: "",
          r,
          list,
        });
      }
      // The core may identify processes that exited since the last local scan.
      const detected = new Set(apps.map((a) => a.path.toLowerCase()));
      for (const c of state.connections) {
        if (
          !c.app ||
          paths.get(c.app.toLowerCase()) ||
          detected.has(c.app.toLowerCase()) ||
          !c.app.toLowerCase().includes(q) ||
          tab === 1
        )
          continue;
        detected.add(c.app.toLowerCase());
        const r =
          appRule(appRules, c.app) ||
          appRules.find((r) => appMatch(r.app, c.app));
        known.add(c.app.toLowerCase());
        known.add(base(c.app).toLowerCase());
        if (tab !== 3 || r)
          result.push({
            key: c.app,
            name: base(c.app),
            status: "内核连接",
            app: c.app,
            domain: "",
            r,
            list: groups.get(c.app.toLowerCase()) || [],
          });
      }
      for (const r of appRules)
        if (
          !known.has(r.app.toLowerCase()) &&
          r.app.toLowerCase().includes(q) &&
          tab !== 1 &&
          tab !== 2
        )
          result.push({
            key: r.id,
            name: base(r.app),
            status: "未检测到",
            app: r.app,
            domain: "",
            r,
            list: groups.get(r.app.toLowerCase()) || [],
          });
    }
    return result;
  }, [
    q,
    state.connections,
    apps,
    rules,
    sites,
    tab,
    state.tabs,
    state.history,
  ]);
  const traffic = useTrafficFilter(candidatesByTab, () => {
    select("");
    show(100);
  });
  const rows = sites ? candidatesByTab : traffic.filtered;
  const row = rows.find((x) => x.key === key) || rows[0];
  const batch = sites && tab > 0;
  const candidates = batch ? rows.filter((r) => !r.r).map((r) => r.domain) : [];
  const selected = candidates.filter((h) => checked.includes(h));
  function addSelected(action: "proxy" | "direct") {
    const additions = selected.map((domain) => ({ ...fresh(domain), action }));
    if (additions.length)
      save({ ...state.policy, rules: [...state.policy.rules, ...additions] });
  }
  const set = (item: Row, action: "proxy" | "direct") => {
    select(item.key);
    upsert({
      ...(item.r || fresh(item.domain, item.app)),
      disabled: false,
      action,
      target: "",
    });
  };
  function quick(x: Row, more = false) {
    return (
      <div className="segments">
        {(["proxy", "direct"] as const).map((v, i) => (
          <button
            key={v}
            aria-label={x.name + (i ? "直连" : "代理")}
            aria-pressed={!x.r?.disabled && x.r?.action === v}
            onClick={(e) => {
              e.stopPropagation();
              set(x, v);
            }}
          >
            {i ? "直连" : "代理"}
          </button>
        ))}
        {more && (
          <button onClick={() => edit(x.r || fresh(x.domain, x.app))}>
            更多 <Ellipsis size={14} />
          </button>
        )}
      </div>
    );
  }
  return (
    <>
      <div className="heading">
        <h1>{sites ? "网站管理" : "应用管理"}</h1>
        <small>{rows.length} 项</small>
        <div className="push flex">
          {!sites && (
            <button aria-label="重新扫描" onClick={scan}>
              <RefreshCw size={16} />
            </button>
          )}
          <button
            className="primary"
            onClick={() => edit(fresh(sites ? " " : "", sites ? "" : " "))}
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
              select("");
              mark([]);
              setTab(i);
              show(100);
            }}
          >
            {x}
          </button>
        ))}
      </div>
      {!sites && traffic.controls}
      {!sites && traffic.live && (
        <p className="flowHint">
          仅统计 Clash 观察到的连接。同一应用可同时出现在直连和代理中。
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
            <span>{sites ? "域名" : "应用"}</span>
            <span>{sites ? "适用范围" : "状态"}</span>
            <span>规则策略</span>
            <span>{sites ? "实际连接" : "流量去向"}</span>
            <span />
          </div>
          {rows.slice(0, limit).map((x) => (
            <div
              key={x.key}
              className={
                "gridRow item " + (x.key === row?.key ? "selected" : "")
              }
              tabIndex={0}
              onKeyDown={(e) => {
                if (e.key === "Enter" && e.target === e.currentTarget)
                  select(x.key);
              }}
              onClick={() => select(x.key)}
            >
              <div className="flex name" title={x.app || x.domain}>
                {batch && !x.r && (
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
                {sites ? (
                  x.child && <span className="muted">└</span>
                ) : (
                  <span className="avatar">{x.name[0]?.toUpperCase()}</span>
                )}
                <b>{x.name}</b>
              </div>
              <span title={x.status}>{x.status}</span>
              {!x.r ||
              (!x.r.disabled && ["proxy", "direct"].includes(x.r.action)) ? (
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
          {!rows.length && (
            <div className="empty">
              {!sites && loadingApps
                ? "正在识别本机应用…"
                : q
                  ? "没有匹配项"
                  : sites
                    ? [
                        "添加网站，为域名指定策略",
                        "暂未收到标签页",
                        "暂无联网域名",
                      ][tab]
                    : "没有符合条件的应用"}
            </div>
          )}
          {rows.length > limit && (
            <button onClick={() => show(limit + 100)}>显示更多</button>
          )}
        </section>
        {row && (
          <aside className="panel detail">
            <h2>{row.name}</h2>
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
              <dd title={row.inherited?.domain}>
                {row.inherited
                  ? "继承 · " + label(row.inherited)
                  : label(row.r)}
              </dd>
              <dt>{sites ? "生效范围" : "运行状态"}</dt>
              <dd>{row.status}</dd>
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
            {!sites && <FlowSummary app={row.app} list={row.list} />}
            {!sites &&
              state.platform === "windows" &&
              row.r &&
              !row.r.disabled &&
              ["proxy", "named"].includes(row.r.action) && (
                <AppProxy rule={row.r} key={row.r.id} />
              )}
            <hr />
            <div className="two">
              <button
                disabled={!row.r || !state.applied || row.r.disabled}
                onClick={() => row.r && reconnect(row.r)}
              >
                立即重连
              </button>
              <button onClick={() => edit(row.r || fresh(row.domain, row.app))}>
                高级设置 ›
              </button>
            </div>
            {row.r && (
              <button className="link subtle" onClick={() => remove(row.r!)}>
                取消设置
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
          { ...r, domain: site ? r.domain : "", exact: site && r.exact },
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
      <datalist id="appPaths">
        {apps.map((a) => (
          <option key={a.path} value={a.path}>
            {a.name}
          </option>
        ))}
      </datalist>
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
          {state.linked ? "保存并应用" : "保存到本地"}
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
        <small>从上到下匹配，拖拽切换至手动排序</small>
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
            if (!title(r).toLowerCase().includes(query.toLowerCase()))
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
                  {i ? "优先级较低" : "命中"} · #
                  {p.rules.findIndex((x) => x.id === r.id) + 1} {title(r)}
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
