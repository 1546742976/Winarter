import {
  Activity,
  ArrowUpRight,
  ChevronDown,
  Plus,
  RotateCw,
  ShieldCheck,
  ArrowDown,
  ArrowUp,
  TriangleAlert,
} from "lucide-react";
import { useApp, type Page } from "./store";
import {
  appDraft,
  appKey,
  appSettings,
  base,
  flowApp,
  fresh,
  label,
  observed,
  proxyRetryLabel,
  size,
  type Connection,
} from "./types";
export function Trend() {
  const { samples, state } = useApp();
  const max = Math.max(1, ...samples.flat());
  const points = (k: number) =>
    samples
      .map(
        (s, i) =>
          ((60 - samples.length + i) * 600) / 59 +
          "," +
          (105 - (s[k] / max) * 98),
      )
      .join(" ");
  return (
    <section className="panel trend">
      <div className="flex">
        <h3>流量趋势</h3>
        <span className="legend">
          <i />
          下载
          <i />
          上传
        </span>
        <small className="push">最近 60 次</small>
      </div>
      <svg
        viewBox="0 0 600 116"
        preserveAspectRatio="none"
        role="img"
        aria-label="下载实线，上传虚线"
      >
        {[8, 41, 74, 107].map((y) => (
          <path key={y} d={"M0 " + y + "h600"} stroke="#2b2b2b" />
        ))}
        {[0, 1].map((i) => (
          <polyline
            key={i}
            points={points(i)}
            fill="none"
            stroke={i ? "#aaa" : "#eee"}
            strokeDasharray={i ? "5 4" : undefined}
            strokeWidth={2}
            vectorEffect="non-scaling-stroke"
          />
        ))}
      </svg>
      <div className="flex muted tiny">
        <ArrowDown size={13} />
        {size(state.totals[0])}
        <ArrowUp size={13} />
        {size(state.totals[1])}
        <span className="push">内核累计</span>
      </div>
    </section>
  );
}
function Dial({ i }: { i: number }) {
  const { state, samples } = useApp(),
    v = state.speed[i],
    peak = Math.max(v, ...samples.map((s) => s[i]));
  const [value, unit] = size(v).split(" ");
  return (
    <div className="dial">
      <svg viewBox="0 0 260 260" aria-hidden>
        {Array.from({ length: 57 }, (_, k) => (
          <line
            key={k}
            x1="130"
            y1="21"
            x2="130"
            y2={k % 4 ? 13 : 8}
            transform={"rotate(" + (-132 + (k * 264) / 56) + " 130 130)"}
            strokeWidth="2"
            stroke={
              peak && k < Math.round((57 * v) / peak) ? "#eee" : "#393939"
            }
          />
        ))}
      </svg>
      <div className="readout">
        <span>{i ? "上传" : "下载"}</span>
        <b>{state.online ? value : "—"}</b>
        <small>{state.online ? unit + "/s" : "等待连接"}</small>
      </div>
      <span className="peak">
        峰值 {state.online ? size(peak) + "/s" : "—"}
      </span>
    </div>
  );
}
export function Dashboard() {
  const {
      state,
      navigate,
      edit,
      upsert,
      confirm,
      error,
      busy,
      retryingProxy,
      retryProxy,
    } = useApp(),
    p = state.policy;
  const counts: [number, string, Page][] = [
    [
      p.rules.filter(
        (r) =>
          !r.domain && !r.disabled && ["proxy", "named"].includes(r.action),
      ).length,
      "代理应用",
      "应用管理",
    ],
    [
      p.rules.filter((r) => !r.domain && !r.disabled && r.action === "direct")
        .length,
      "直连应用",
      "应用管理",
    ],
    [
      p.rules.filter((r) => r.domain && !r.disabled).length,
      "网站规则",
      "网站管理",
    ],
    [state.conflicts.length + state.warnings.length, "异常规则", "规则管理"],
  ];
  const groups = new Map<string, Connection[]>();
  for (const c of state.connections)
    if (flowApp(c)) {
      const key = appKey(flowApp(c), state.platform);
      const arr = groups.get(key) || [];
      arr.push(c);
      groups.set(key, arr);
    }
  const recent = [...groups.entries()].slice(0, 4);
  return (
    <div className="dashboard">
      <div className="dashMain">
        <div className="overview">
          <div className="flex">
            <h1>网络概览</h1>
            <span className="muted">Clash Verge Rev</span>
            <small className="push">实时速率</small>
          </div>
          <div className="gauges">
            <Dial i={0} />
            <div className="activeCount">
              <Activity size={18} />
              <strong>{state.online ? state.connectionCount : "—"}</strong>
              <small>活跃连接</small>
            </div>
            <Dial i={1} />
          </div>
          <div className="counts">
            {counts.map(([n, text, page]) => (
              <button key={text} onClick={() => navigate(page)}>
                <b>{n}</b>
                <span>{text}</span>
              </button>
            ))}
          </div>
        </div>
        <div className="quick">
          <h2>快捷控制</h2>
          <button onClick={() => navigate("设置")}>
            <span>默认代理</span>
            <small>{p.defaultProxy || "选择策略组"}</small>
            <ChevronDown size={15} />
          </button>
          <button
            className="proxyRetry"
            aria-label="代理阻断重连"
            aria-busy={retryingProxy}
            title="重新检测 Clash 和被自动阻断的代理，保留手动阻断与已有连接"
            disabled={busy}
            onClick={retryProxy}
          >
            <span>代理阻断重连</span>
            <small>
              {retryingProxy ? "检测中…" : proxyRetryLabel(state, error)}
            </small>
            <RotateCw size={16} aria-hidden />
          </button>
          <button onClick={() => navigate("安全保护")}>
            <span>断网保护</span>
            <small>{state.guard}</small>
            <ShieldCheck size={16} />
          </button>
          <button onClick={() => navigate("规则管理")}>
            <span>异常规则</span>
            <small>
              {counts[3][0] ? counts[3][0] + " 条待处理" : "暂无异常"}
            </small>
            {counts[3][0] ? (
              <TriangleAlert size={16} />
            ) : (
              <ArrowUpRight size={16} />
            )}
          </button>
          <button className="primary" onClick={() => edit(fresh())}>
            <Plus />
            添加规则
          </button>
        </div>
      </div>
      <div className="dashBottom">
        <Trend />
        <section className="panel recent">
          <div className="flex">
            <h3>最近联网应用</h3>
            <button className="link push" onClick={() => navigate("应用管理")}>
              查看全部 <ArrowUpRight size={14} />
            </button>
          </div>
          {!recent.length && (
            <div className="empty small">
              {!state.online
                ? "连接 Clash 后显示应用流量"
                : "暂无可识别的联网进程"}
            </div>
          )}
          {recent.map(([key, list]) => {
            const path = flowApp(list[0]);
            const { r: own, inherited } = appSettings(
              p.rules,
              path,
              state.platform,
            );
            const r = inherited || own;
            return (
              <div className="row" key={key}>
                <button
                  className="text"
                  title={path}
                  onClick={() => navigate("应用管理", base(path))}
                >
                  {base(path)}
                </button>
                <small>{observed(list)}</small>
                <select
                  title={
                    inherited
                      ? "继承自 " + inherited.app + "，更改只影响 " + path
                      : path
                  }
                  aria-label={base(path) + " 策略"}
                  value={r?.disabled ? "" : r?.action || ""}
                  onChange={(e) => {
                    const v = e.target.value;
                    const rule = own || fresh("", path);
                    const apply = () =>
                      upsert({
                        ...rule,
                        action: v as "proxy" | "direct" | "follow",
                        target: "",
                        disabled: false,
                      });
                    if (v === "more") edit(appDraft(path, own, inherited));
                    else if (path === base(path))
                      confirm(
                        "设置全部同名程序？",
                        "未识别安装目录。此操作会影响所有名为 " +
                          path +
                          " 的程序。",
                        "设置全部同名程序",
                        apply,
                      );
                    else apply();
                  }}
                >
                  <option disabled value="">
                    未设置
                  </option>
                  <option value="direct">直连</option>
                  <option value="proxy">默认代理</option>
                  <option value="follow">跟随 Clash</option>
                  {r && ["named", "block"].includes(r.action) && (
                    <option disabled value={r.action}>
                      {label(r)}
                    </option>
                  )}
                  <option value="more">更多设置…</option>
                </select>
              </div>
            );
          })}
        </section>
      </div>
    </div>
  );
}
