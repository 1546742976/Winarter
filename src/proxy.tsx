import { useEffect, useState } from "react";
import { Play, RotateCw } from "lucide-react";
import { rpc } from "./api";
import { useApp } from "./store";
import { base, type Rule } from "./types";

type Sample = {
  id: string;
  processes: number;
  local: number;
  external: number;
  known: boolean;
  pf: boolean;
  excluded: boolean;
};
type Report = {
  rev: number;
  port: number;
  bypassRequested?: boolean;
  bypassPort?: number;
  status: "ready" | "missing" | "foreign" | "offline" | "handshake";
  tun: boolean;
  system: boolean;
  envCount: number;
  paused: boolean;
  linked: boolean;
  applied: boolean | null;
  pfInstalled: boolean;
  pfRunning: boolean;
  pfDriver: boolean;
  watching: boolean;
  healthy: boolean;
  autostart: boolean;
  rows: Sample[];
};
const statusText = {
  ready: "SOCKS5 握手通过",
  missing: "未发现混合端口",
  foreign: "端口被其他进程占用",
  offline: "端口未监听",
  handshake: "SOCKS5 握手失败",
};
function reason(report: Report) {
  if (report.paused) return "专用代理已手动暂停";
  if (report.status !== "ready") return statusText[report.status];
  if (!report.linked || report.applied !== true) return "尚未确认应用规则生效";
  if (report.bypassRequested && (report.tun || !report.bypassPort))
    return report.tun ? "请先关闭 TUN 以恢复独立直连" : "独立直连入口尚未就绪";
  return "";
}
function running(report: Report, watching = report.watching) {
  if (!watching) return report.autostart ? "守护已停止" : "守护未开启";
  return report.healthy ? "守护运行中" : "守护等待检查";
}
type Action =
  | "check"
  | "configure"
  | "start"
  | "restart"
  | "enable"
  | "disable"
  | "export"
  | "launch";
function useProxyCheck() {
  const { state, tell, say } = useApp();
  const [report, setReport] = useState<Report>();
  const [pending, setPending] = useState<Action>();
  const [watching, setWatching] = useState<boolean>();
  const [error, setError] = useState("");
  const working = !!pending;
  useEffect(() => {
    if (working) return;
    let active = true;
    const refresh = async () => {
      if (document.hidden) return;
      try {
        const live = await rpc<boolean>("appProxy", { action: "watching" });
        if (active) setWatching(live);
      } catch {
        // A full check or the manual recovery action can still be used.
        if (active) setWatching(undefined);
      }
    };
    refresh();
    const timer = window.setInterval(refresh, 8000);
    window.addEventListener("focus", refresh);
    return () => {
      active = false;
      window.clearInterval(timer);
      window.removeEventListener("focus", refresh);
    };
  }, [working]);
  async function check(action: Action = "check", rule?: Rule) {
    if (working) return;
    setPending(action);
    setError("");
    try {
      let next = await rpc<Report>("appProxy", {
        action,
        rev: state.rev,
        id: rule?.id,
        app: rule?.app,
      });
      if (action === "disable" || action === "launch") {
        tell(
          action === "disable"
            ? "已停止应用守护并取消其登录自启"
            : "已发出启动请求，请检查实际流量去向",
        );
        next = await rpc<Report>("appProxy", { action: "check" });
      }
      setReport(next);
      setWatching(next.watching);
      if (action === "export")
        tell("已生成 proxifyre-rule.json，原服务配置保持不变");
      if (action === "configure")
        tell(reason(next) || "已更新本机代理启动配置，现有进程保持不变");
      if (action === "enable" || action === "start" || action === "restart") {
        if (!next.watching) throw new Error("守护未运行，请重新检查代理");
        if (action === "enable") tell("应用守护已启动，登录后自动运行");
        else
          tell(
            (action === "restart" ? "应用守护已重启" : "应用守护已开启") +
              (next.healthy ? "" : "，等待脚本完成检查"),
          );
      }
    } catch (e) {
      setError(String(e));
      say(e);
    } finally {
      setPending(undefined);
    }
  }
  const live = watching ?? report?.watching;
  const restart = live === true;
  const Icon = restart ? RotateCw : Play;
  const watchButton = (
    <button
      className="primary"
      disabled={working}
      title="只操作应用代理守护脚本，保留当前登录自启设置"
      onClick={() => check(restart ? "restart" : "start")}
    >
      <Icon size={14} aria-hidden />
      {pending === "restart"
        ? "重启中…"
        : pending === "start"
          ? "开启中…"
          : restart
            ? "重启守护"
            : "开启守护"}
    </button>
  );
  return {
    report: report?.rev === state.rev ? report : undefined,
    working,
    pending,
    watching: live,
    watchButton,
    error,
    check,
  };
}

export function AppProxy({ rule }: { rule: Rule }) {
  const { confirm, navigate, state } = useApp();
  const { working, pending, watching, watchButton, report, check, error } =
    useProxyCheck();
  const sample = report?.rows.find((r) => r.id === rule.id);
  const warning =
    report &&
    (reason(report) ||
      (!sample
        ? "该规则已被更高优先级规则覆盖"
        : !sample.known
          ? "请选取本机程序的完整路径"
          : ""));
  return (
    <section className="appProxy">
      <div className="flex">
        <b>应用代理</b>
        <button className="link push" onClick={() => navigate("安全保护")}>
          守护设置 ›
        </button>
      </div>
      {report && (
        <p>
          端口 {report.port || "—"} · {statusText[report.status]} ·{" "}
          {running(report, watching)}
        </p>
      )}
      {sample && report && (
        <>
          <p>
            {sample.processes
              ? sample.local
                ? "已连接本机代理"
                : sample.external
                  ? "发现外部连接"
                  : "等待流量"
              : "应用未运行"}{" "}
            · 本机代理 {sample.local} · 外部 TCP {sample.external}
          </p>
          {sample.external > 0 && (
            <p>外部连接也可能经过 TUN，请结合上方实际去向判断。</p>
          )}
          {report.pfInstalled && (
            <p>
              ProxiFyre{" "}
              {sample.excluded
                ? "已排除"
                : sample.pf
                  ? report.pfRunning
                    ? "已列入转发"
                    : "已列入，服务已停止"
                  : "未列入转发"}
            </p>
          )}
        </>
      )}
      {warning && <p role="status">{warning}</p>}
      {error && <p role="alert">{error}</p>}
      <div className="flex wrap">
        <button disabled={working} onClick={() => check("configure")}>
          {pending === "configure" ? "检测中…" : "检测与配置"}
        </button>
        {watchButton}
        {sample && (
          <button
            disabled={
              working ||
              !!warning ||
              !!sample.processes ||
              !state.applied ||
              state.processOff
            }
            onClick={() =>
              confirm(
                "以代理启动 " + base(rule.app) + "？",
                <>
                  仅向本次启动及其子进程传入代理变量。部分程序会忽略这些变量。
                  <p className="path">{rule.app}</p>
                </>,
                "启动应用",
                () => check("launch", rule),
              )
            }
          >
            代理启动
          </button>
        )}
      </div>
      {sample?.processes ? (
        <p>使用新启动配置前请先退出该应用。现有连接不受影响。</p>
      ) : null}
    </section>
  );
}

export function ProxyWatch() {
  const { working, pending, watching, watchButton, report, check, error } =
    useProxyCheck();
  const { confirm } = useApp();
  useEffect(() => {
    check();
  }, []);
  return (
    <section className="panel proxyWatch">
      <div className="flex wrap">
        <h3>应用代理守护</h3>
        {report && (
          <span className="chip" role="status">
            {running(report, watching)}
          </span>
        )}
        <button className="push" onClick={() => check()} disabled={working}>
          {pending === "check" ? "检测中…" : "检查代理"}
        </button>
        {watchButton}
        {(watching || report?.autostart) && (
          <button
            disabled={working}
            title="停止应用守护并取消登录自启"
            onClick={() => check("disable")}
          >
            {pending === "disable"
              ? "关闭中…"
              : watching
                ? "关闭守护"
                : "取消登录自启"}
          </button>
        )}
      </div>
      <div className="flex wrap">
        <small>开启或重启仅影响守护脚本，保留登录自启设置。</small>
        {report &&
          (report.autostart ? (
            <small>登录自启已开</small>
          ) : (
            <button
              className="link"
              onClick={() =>
                confirm(
                  "开启应用守护登录自启？",
                  "当前账户登录后自动检测已启用的代理应用，跟随规则和端口更新启动配置。不会重启应用或改变系统代理。",
                  "确认开启",
                  () => check("enable"),
                )
              }
              disabled={working}
            >
              开启登录自启
            </button>
          ))}
      </div>
      {error && <p role="alert">{error}</p>}
      {report && (
        <>
          <p>
            混合端口 {report.port || "—"} · {statusText[report.status]} ·
            系统代理{report.system ? "匹配" : "未匹配"} · 用户代理变量{" "}
            {report.envCount}/5 · TUN {report.tun ? "已开" : "未开"}
          </p>
          <p>
            {report.rows.length} 个代理应用 ·{" "}
            {report.rows.filter((r) => r.known).length} 个有效路径 ·{" "}
            {report.rows.filter((r) => r.local).length} 个已连接本机代理
          </p>
          {reason(report) && (
            <p role="status">{reason(report)}。已暂停生成应用启动配置。</p>
          )}
          <p>
            ProxiFyre{" "}
            {report.pfInstalled
              ? report.pfRunning
                ? "运行中"
                : "已停止"
              : "未安装"}{" "}
            · 驱动{report.pfDriver ? "运行中" : "未运行"} · 当前配置覆盖{" "}
            {report.rows.filter((r) => r.pf).length} 个应用
          </p>
          <div className="flex wrap">
            <button
              disabled={
                working ||
                !!reason(report) ||
                !report.rows.some((r) => r.known && !r.excluded)
              }
              onClick={() => check("export")}
            >
              导出 ProxiFyre 规则
            </button>
            <small>仅导出符合条件的程序路径，不覆盖原配置。</small>
          </div>
        </>
      )}
      <p>
        守护独立运行，每 8
        秒检查一次，仅维护本机启动配置。请在应用管理中选择「代理启动」。
      </p>
    </section>
  );
}
