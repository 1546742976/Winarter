import { useState, useEffect, type ReactNode } from "react";
import { ArrowDown, ArrowUp, ExternalLink, RefreshCw } from "lucide-react";
import { useApp } from "./store";
import { Trend } from "./dashboard";
import {
  appRule,
  base,
  connectionDirection,
  route,
  flowApp,
  size,
  type Action,
  type EdgeUpdate,
} from "./types";
import { edgeConfirmed, edgeUpdateText } from "./edge";
import { connectionText, portText } from "./gameFlows";
import { useTrafficFilter } from "./traffic";
import { siteIndex } from "./catalog";
import { siteName, siteQuery, siteMatches } from "./sites";
import { ProxyWatch } from "./proxy";
import { rpc, frame } from "./api";
import pkg from "../package.json";
function Setting({
  name,
  description,
  children,
}: {
  name: string;
  description: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="setting">
      <div>
        <h3>{name}</h3>
        <p>{description}</p>
      </div>
      <div className="flex wrap">{children}</div>
    </div>
  );
}
function EdgeSettings() {
  const { state, error, say, tell, refresh } = useApp();
  const [checking, setChecking] = useState(false);
  const update = error ? undefined : state.edge?.update;
  async function sync() {
    setChecking(true);
    try {
      const status = await rpc<EdgeUpdate>("edgeStatus");
      if (edgeConfirmed(status, pkg.version)) {
        tell(edgeUpdateText(status, pkg.version));
      } else {
        const { requested } = await rpc<{ requested: number }>("edgeSync");
        tell(
          requested
            ? "已请求重载，正在等待 Edge 回报实际版本。"
            : "未找到运行中的托管扩展，请检查扩展目录、启用状态和本机通信。",
        );
      }
      await refresh();
    } catch (e) {
      say(e);
    } finally {
      setChecking(false);
    }
  }
  return (
    <Setting
      name="Edge 扩展自动更新"
      description={edgeUpdateText(update, pkg.version)}
    >
      <button disabled={checking} onClick={sync}>
        {checking
          ? "检查中…"
          : edgeConfirmed(update, pkg.version)
            ? "重新核验"
            : "同步并核验"}
      </button>
    </Setting>
  );
}

type McpState = { version?: string; command?: string | null };
function McpSettings() {
  const { confirm, tell } = useApp();
  const [state, setState] = useState<McpState>();
  const [busy, setBusy] = useState("");
  const [result, status] = useState("");
  const [format, setFormat] = useState("codex");
  const path = state?.command;
  const installed = !!state?.version;
  const config =
    format === "codex"
      ? "[mcp_servers.winarter]\ncommand = " +
        JSON.stringify(path) +
        '\nargs = ["--mcp"]'
      : JSON.stringify(
          { mcpServers: { winarter: { command: path, args: ["--mcp"] } } },
          null,
          2,
        );
  async function operate(
    op: "mcpStatus" | "mcpInstall" | "mcpRemove" | "mcpCheck",
  ) {
    setBusy(op);
    status("");
    try {
      if (op !== "mcpCheck") {
        const next = await rpc<McpState>(op);
        setState(next);
        if (op === "mcpRemove") {
          status("已卸载。再次安装前，请在客户端停用旧配置。");
          return;
        }
        if (op === "mcpStatus" || !next.command) return;
        setBusy("mcpCheck");
      }
      const info = await rpc<{
        version: string;
        count: number;
        running: boolean | null;
        worker: "ready" | "busy" | "stopped" | "unknown";
        online: boolean | null;
      }>("mcpCheck");
      status(
        "本机握手成功 · v" +
          info.version +
          " · " +
          info.count +
          " 个工具 · " +
          (info.worker === "busy"
            ? "后台忙，稍后重试 · Clash 状态未知"
            : info.worker === "ready"
              ? "已连接后台 · Clash " + (info.online ? "在线" : "离线")
              : info.worker === "stopped"
                ? "后台未运行"
                : "后台状态未知，稍后重试"),
      );
    } catch (e) {
      status(String(e));
      if (op !== "mcpStatus") {
        setState(await rpc<McpState>("mcpStatus").catch(() => undefined));
      }
    } finally {
      setBusy("");
    }
  }
  useEffect(() => {
    void operate("mcpStatus");
  }, []);
  const title = !state
    ? busy || !result
      ? "正在检查安装状态…"
      : "无法读取安装状态"
    : !installed
      ? "未安装"
      : "v" + state.version + (path ? " · 已安装" : " · 需要更新或修复");
  return (
    <>
      <h2 className="sectionTitle">MCP 服务</h2>
      <section className="panel settings">
        <Setting
          name={"本机只读连接 · " + title}
          description={
            installed
              ? "由客户端按需启动，随 Winarter 更新。升级后重新连接客户端即可使用新版本。"
              : "可选组件，已内置。安装后可查询连接状态、统计规则、测试匹配和批量分类。无需下载，不会自动配置客户端。"
          }
        >
          {!state ? (
            !busy &&
            result && (
              <button onClick={() => operate("mcpStatus")}>重试检测</button>
            )
          ) : path ? (
            <button disabled={!!busy} onClick={() => operate("mcpCheck")}>
              {busy === "mcpCheck" ? "握手中…" : "检测 MCP 连接"}
            </button>
          ) : (
            <button
              className="primary"
              disabled={!!busy}
              onClick={() => operate("mcpInstall")}
            >
              {busy === "mcpInstall"
                ? "正在安装…"
                : !installed
                  ? "安装 MCP 服务"
                  : state.version === pkg.version
                    ? "修复 MCP 服务"
                    : "更新 MCP 服务"}
            </button>
          )}
          {installed && (
            <button
              disabled={!!busy}
              onClick={() =>
                confirm(
                  "卸载 MCP 服务？",
                  "客户端将无法再建立新连接。请在客户端断开已有会话并移除对应配置。分流规则和系统保护会保留。",
                  "确认卸载",
                  () => void operate("mcpRemove"),
                )
              }
            >
              {busy === "mcpRemove" ? "正在卸载…" : "卸载 MCP 服务"}
            </button>
          )}
        </Setting>
        {result && (
          <p className="mcpStatus" role="status">
            {result}
          </p>
        )}
        {path && (
          <details className="mcpSetup">
            <summary>连接 Codex 或其他 MCP 客户端</summary>
            <div className="flex">
              <select
                aria-label="MCP 配置格式"
                value={format}
                onChange={(e) => setFormat(e.target.value)}
              >
                <option value="codex">Codex · TOML</option>
                <option value="json">通用 · JSON</option>
              </select>
              <button
                onClick={async () => {
                  try {
                    await navigator.clipboard.writeText(config);
                    tell("已复制 MCP 配置");
                  } catch {
                    tell("请选中下方配置复制");
                  }
                }}
              >
                复制配置
              </button>
            </div>
            <pre>{config}</pre>
            <p>
              将配置合并到
              {format === "codex"
                ? " Codex 的 config.toml"
                : "客户端的 MCP 配置"}
              ，保留原有服务。如果已有 winarter 条目，替换其中的启动路径即可。
              重新连接后调用 winarter_status 验证。此处检测只验证本机连接器。
            </p>
          </details>
        )}
      </section>
    </>
  );
}
export function Options({ guard }: { guard: boolean }) {
  const {
      state,
      run,
      confirm,
      change,
      refresh,
      navigate,
      save,
      tell,
      say,
      busy,
    } = useApp(),
    p = state.policy;
  const [proxy, setProxy] = useState(p.defaultProxy);
  const chosenProxy = proxy.trim() || (state.online ? state.suggestion : "");
  const [code, setCode] = useState("");
  const [detecting, setDetecting] = useState(false);
  const mode = state.mode.toLowerCase();
  const unavailable =
    !state.linked || !state.applied || !state.online
      ? "先接入运行中的 Clash Verge，切到规则模式。"
      : state.tun !== false
        ? "请关闭 Clash TUN 模式。TUN 会再次接管系统流量。"
        : "";
  const legacy = state.legacyDirectCount || 0;
  const modeLabel =
    { rule: "规则模式", global: "全局模式", direct: "直连模式" }[mode] ||
    state.mode;
  const transport = {
    servicePipe: "服务模式",
    pipe: "本机管道",
    unix: "本机套接字",
    http: "本机 HTTP",
    "": "",
  }[state.transport];
  const [system, setSystem] = useState({
    autostart: false,
    verge: false,
    platform: "",
    guardVersion: null as string | null,
  });
  const loadOptions = () =>
    rpc<typeof system>("options").then(setSystem).catch(say);
  useEffect(() => {
    loadOptions();
  }, []);
  async function detect() {
    setDetecting(true);
    try {
      await Promise.all([refresh(true), loadOptions()]);
    } finally {
      setDetecting(false);
    }
  }
  useEffect(() => setProxy(p.defaultProxy), [p.defaultProxy]);
  const task = (op: string, fields: object, message: string) =>
    run(async () => {
      await rpc(op, fields);
      tell(message);
    });
  function guardSetup(remove = false, sync = false) {
    confirm(
      remove
        ? "卸载保护服务？"
        : sync
          ? "更新保护服务到 " + pkg.version + "？"
          : "安装系统保护服务？",
      remove
        ? "停止 Winarter Guard，释放本程序的动态过滤规则。"
        : sync
          ? "Windows 将请求管理员授权。升级会短暂重启运行中的服务，保留原用户和启动方式。正在拦截时请先恢复代理连接。"
          : "Windows 将请求管理员授权。服务用于在内核失效时阻断受保护应用的外连。操作只影响当前授权用户，始终允许本机回环连接。",
      remove ? "卸载" : "继续授权",
      () =>
        run(async () => {
          await rpc("guard", { remove, sync });
          await loadOptions();
          tell(
            remove
              ? "已卸载保护服务"
              : sync
                ? "保护服务已同步"
                : "已安装，正在等待服务状态",
          );
        }),
    );
  }
  if (guard)
    return (
      <>
        <div className="heading">
          <h1>安全保护</h1>
          <span className="chip">{state.guard}</span>
        </div>
        <section className="panel settings">
          <Setting
            name="系统级断网保护"
            description="默认启用。需安装 Windows 保护服务，完成 Clash 接入后生效。仅对按完整程序路径设置的代理应用生效。"
          >
            <button
              onClick={() =>
                p.protect
                  ? confirm(
                      "关闭断网保护？",
                      "代理异常时将无法阻止应用直连。",
                      "关闭保护",
                      () => save({ ...p, protect: false }),
                    )
                  : save({ ...p, protect: true })
              }
            >
              {p.protect ? "关闭保护" : "开启保护"}
            </button>
          </Setting>
          <Setting
            name="Windows 保护服务"
            description={
              system.platform === "windows"
                ? (system.guardVersion
                    ? "Guard " +
                      (system.guardVersion === "unknown"
                        ? "版本未知"
                        : system.guardVersion) +
                      " · Winarter " +
                      pkg.version +
                      "。升级主程序时一并更新。"
                    : "未安装。") +
                  "更改服务需要管理员授权。后台停止心跳后会释放过滤。"
                : "仅 Windows 可用。"
            }
          >
            {!system.guardVersion && (
              <button
                disabled={system.platform !== "windows"}
                onClick={() => guardSetup()}
              >
                安装服务
              </button>
            )}
            {system.guardVersion && system.guardVersion !== pkg.version && (
              <button onClick={() => guardSetup(false, true)}>更新服务</button>
            )}
            {system.guardVersion && (
              <button onClick={() => guardSetup(true)}>卸载</button>
            )}
          </Setting>
          <Setting
            name="同地区自动切换"
            description={
              <>
                按节点名称识别地区。首选失效后，优先使用同地区延迟较低的可用节点，首选恢复后自动切回。
                {state.applied &&
                  state.regionSwitches?.map(({ from, to }, i) => (
                    <span className="regionRoute" key={i}>
                      {from} → <strong>{to}</strong>
                    </span>
                  ))}
              </>
            }
          >
            <button
              aria-label="同地区自动切换"
              aria-pressed={p.sameRegion !== false}
              disabled={busy}
              onClick={() => save({ ...p, sameRegion: p.sameRegion === false })}
            >
              {p.sameRegion === false ? "开启" : "已开启"}
            </button>
          </Setting>
          <Setting
            name="备用策略"
            description={
              p.sameRegion === false
                ? "首选失效后，先尝试规则的备用策略，再尝试默认代理。"
                : "无法识别地区或没有可用的同地区节点时，先尝试规则的备用策略，再尝试默认代理。"
            }
          >
            <button onClick={() => navigate("规则管理")}>检查规则</button>
          </Setting>
          <Setting
            name="所有备用均不可用"
            description="阻断只针对受影响的规则。直连或跟随 Clash 可能暴露真实网络地址。"
          >
            <select
              aria-label="最终处理"
              value={p.lastResort}
              onChange={(e) => {
                const lastResort = e.target.value as Action;
                const go = () => save({ ...p, lastResort });
                if (lastResort === "block") go();
                else
                  confirm(
                    "更改最终处理方式？",
                    "所有代理失效时可能直接联网。",
                    "确认更改",
                    go,
                  );
              }}
            >
              <option value="block">阻断并提醒</option>
              <option value="follow">跟随 Clash</option>
              <option value="direct">直连</option>
            </select>
          </Setting>
        </section>
        {system.platform === "windows" && <ProxyWatch key={state.rev} />}
        <section className="panel explain">
          <h3>保护范围</h3>
          <p>
            Clash
            内核失联时，已授权的扩展会尽量只阻止目标网站的新请求。已有连接、后台进程、未安装扩展的浏览器及故障检测期间的访问存在保护缺口。域名规则不会自动阻断整个浏览器。
          </p>
          <p>
            网络监控只反映内核能看到的连接。请在 Clash
            中启用规则模式，检查系统代理或 TUN 是否已接管目标应用。
          </p>
        </section>
      </>
    );
  return (
    <>
      <div className="heading">
        <h1>设置</h1>
        <small>Winarter v{pkg.version}</small>
        <button className="push" onClick={detect} disabled={detecting}>
          <RefreshCw size={15} />
          {detecting ? "检测中…" : "重新检测"}
        </button>
      </div>
      <h2 className="sectionTitle">Clash Verge Rev</h2>
      <section className="panel settings">
        <Setting
          name={
            state.online
              ? state.linked
                ? "已接入当前配置"
                : "已连接 Clash Verge Rev"
              : system.verge
                ? "已找到配置，等待内核连接"
                : "未找到运行配置"
          }
          description={
            state.online
              ? [
                  "Mihomo " + state.version,
                  transport,
                  modeLabel,
                  state.targets.length + " 个策略组或节点",
                  mode !== "rule" && "请先切换到规则模式",
                ]
                  .filter(Boolean)
                  .join(" · ")
              : state.pendingSync
                ? "设置已保存在本机，原订阅恢复后自动同步。"
                : "直连和游戏加速可独立使用。需要代理时再打开 Clash Verge Rev 并激活订阅。"
          }
        >
          {state.linked ? (
            <button
              onClick={() =>
                state.online
                  ? confirm(
                      "解除接入？",
                      "恢复接入前的订阅脚本和原有规则。保留本地规则库。",
                      "恢复并解除",
                      () => change("unlink", {}, "已恢复原有配置"),
                    )
                  : confirm(
                      "离线恢复订阅脚本？",
                      "这会解除保护，并恢复接入前的脚本。当前内核状态无法核实，请在下次启动 Verge 后重新激活订阅。",
                      "离线恢复",
                      () =>
                        change(
                          "restoreOffline",
                          {},
                          "脚本已恢复，请在 Verge 中重新激活订阅",
                        ),
                    )
              }
            >
              解除接入
            </button>
          ) : (
            <button
              className="primary"
              disabled={!state.online || mode !== "rule"}
              onClick={() =>
                confirm(
                  "接入当前订阅？",
                  (chosenProxy
                    ? "默认代理将使用「" + chosenProxy + "」。"
                    : "当前没有默认代理。") +
                    "接入会备份订阅扩展脚本，添加 Winarter 规则并重新加载内核。原有规则继续保留，首次接入可能短暂影响网络。",
                  "备份并接入",
                  () =>
                    change(
                      "link",
                      { defaultProxy: chosenProxy },
                      "已完成配置接入",
                    ),
                )
              }
            >
              备份并接入
            </button>
          )}
        </Setting>
        {system.platform === "windows" && (
          <Setting
            name="独立直连 · 绕过 Clash"
            description={
              p.bypassClash
                ? !state.linked || (state.online && state.tun !== false)
                  ? unavailable
                  : (state.bypassStatus || "正在核对本机代理") +
                    (state.bypassPort
                      ? " · 127.0.0.1:" + state.bypassPort
                      : "") +
                    "。已绕过 " +
                    (state.bypassCount || 0) +
                    " 条。" +
                    (legacy
                      ? "仍有 " +
                        legacy +
                        " 条直连经过 Clash，对局结束再重开对应程序。"
                      : "仅退出界面可保留连接。")
                : unavailable ||
                  "使用系统代理或代理变量的应用和网站，命中直连规则后由 Winarter 直接联网。退出 Clash 时，已绕过的连接继续传输。"
            }
          >
            {p.bypassClash && (
              <button className="link" onClick={() => navigate("网络监控")}>
                查看连接
              </button>
            )}
            <button
              aria-label="独立直连 · 绕过 Clash"
              aria-pressed={!!p.bypassClash}
              disabled={!p.bypassClash && !!unavailable}
              onClick={() =>
                confirm(
                  p.bypassClash ? "关闭独立直连？" : "开启独立直连？",
                  p.bypassClash
                    ? "恢复仍指向 Winarter 的代理设置。新连接使用原来的网络路径，已建立的连接会继续到自然结束。"
                    : "将当前指向 Clash 的 Windows 系统代理和用户代理变量交给 Winarter 后台。直连走系统网络，代理仍交给 Clash。已有连接无法迁移，请在对局结束后重开游戏。固定代理、自带隧道和 TUN 不在接管范围内。请保持 Winarter 后台运行。",
                  p.bypassClash ? "关闭并恢复" : "开启独立直连",
                  () => save({ ...p, bypassClash: !p.bypassClash }),
                )
              }
            >
              {p.bypassClash ? "已开启" : "开启"}
            </button>
          </Setting>
        )}
        {system.platform === "windows" && (
          <Setting
            name="Clash 退出时保持直连"
            description={
              p.bypassClash
                ? "独立直连已单独处理直连规则。此开关控制确认 Clash 退出后，未设置规则的请求能否直接联网。指定代理和阻断规则仍受保护。"
                : p.keepDirect
                  ? state.linked
                    ? state.directStatus || "正在核对本机代理"
                    : "首次接入 Clash 后开始核对本机代理。"
                  : "Clash 和加速器可以独立运行。开启后，自动处理 Clash 退出时残留的 Windows 代理设置。"
            }
          >
            <button
              aria-pressed={!!p.keepDirect}
              aria-label="Clash 退出时保持直连"
              onClick={() =>
                confirm(
                  p.keepDirect ? "关闭直连恢复？" : "开启直连恢复？",
                  p.bypassClash
                    ? "仅影响没有匹配规则的请求。开启后，这些请求在确认 Clash 端口关闭时会直接联网。关闭后，只有指定直连的请求能继续通过独立直连入口联网。"
                    : p.keepDirect
                      ? "将停止调整系统代理，并归还暂时停用的代理变量。若 Clash 仍未启动，读取这些变量的程序会连不上。"
                      : "仅在已核实的本机 Clash 端口停止后，暂时停用指向它的系统代理和当前用户的代理变量，恢复连接后再还原。未受保护的程序也能直接联网。已打开的程序需重启才能读取新变量。保留断网保护和浏览器扩展设置。",
                  p.keepDirect ? "关闭恢复" : "开启恢复",
                  () => save({ ...p, keepDirect: !p.keepDirect }),
                )
              }
            >
              {p.keepDirect ? "已开启" : "开启"}
            </button>
          </Setting>
        )}
        <Setting
          name="默认代理"
          description="选择已有策略组或节点。若选中的策略组实际指向直连，Winarter 会按失效处理。"
        >
          <input
            list="targets"
            placeholder={
              state.online && state.suggestion
                ? "建议 · " + state.suggestion
                : "输入或选择名称"
            }
            value={proxy}
            onChange={(e) => setProxy(e.target.value)}
          />
          <button
            disabled={!proxy.trim() || proxy === p.defaultProxy}
            onClick={() => save({ ...p, defaultProxy: proxy.trim() })}
          >
            保存
          </button>
        </Setting>
        <Setting
          name="导出分流规则"
          description="导出 Mihomo YAML 片段至下载目录。导入前核对目标客户端的策略组名称与子规则支持。"
        >
          <button
            onClick={() =>
              run(async () =>
                tell("已导出 " + (await rpc<string>("exportFile"))),
              )
            }
          >
            导出规则
          </button>
        </Setting>
      </section>
      <McpSettings />
      <h2 className="sectionTitle">浏览器扩展</h2>
      <section className="panel settings">
        {system.platform === "windows" && <EdgeSettings />}
        {system.platform === "macos" && (
          <Setting
            name="Safari 配对 · 预览"
            description="在 Safari 的 Winarter 扩展内输入本机配对码。重新生成会撤销旧配对。请勿把配对码分享给别人。"
          >
            {code && (
              <input
                aria-label="Safari 配对码"
                value={code}
                readOnly
                onFocus={(e) => e.target.select()}
              />
            )}
            <button
              onClick={() =>
                run(async () =>
                  setCode(await rpc<string>("safariPair", { on: true })),
                )
              }
            >
              {code ? "重新生成" : "生成配对码"}
            </button>
            <button
              onClick={() =>
                run(async () => {
                  await rpc("safariPair", { on: false });
                  setCode("");
                  tell("已解除配对");
                })
              }
            >
              解除配对
            </button>
          </Setting>
        )}
        <Setting
          name="本机通信"
          description="先注册本机通信，再在浏览器扩展页加载 chromium 文件夹。Firefox 使用 firefox 文件夹。扩展不读取 Clash 密钥。"
        >
          <button
            onClick={() =>
              task("register", { on: true }, "已注册，请打开扩展目录并加载扩展")
            }
          >
            注册通信
          </button>
          <button onClick={() => task("extensions", {}, "已打开扩展目录")}>
            扩展目录
            <ExternalLink size={14} />
          </button>
          <button onClick={() => task("register", { on: false }, "已取消注册")}>
            取消注册
          </button>
        </Setting>
      </section>
      <h2 className="sectionTitle">后台与隐私</h2>
      <section className="panel settings">
        <Setting
          name="登录后启动后台"
          description="不弹出主窗口。退出桌面界面仍保留后台服务。"
        >
          <button
            onClick={() =>
              run(async () => {
                const v = await rpc<boolean>("autostart", {
                  on: !system.autostart,
                });
                setSystem({ ...system, autostart: v });
              })
            }
          >
            {system.autostart ? "已开启 · 关闭" : "开启自启"}
          </button>
        </Setting>
        <Setting
          name="本地联网历史"
          description="默认只保存在内存中。开启后最多保存 500 个域名，可能包含无痕访问，不保存完整网址。关闭时清空历史。"
        >
          <button
            onClick={() => save({ ...p, historyPaused: !p.historyPaused })}
          >
            {p.historyPaused ? "继续记录" : "暂停记录"}
          </button>
          <button
            onClick={() =>
              confirm(
                p.history ? "关闭并清空历史？" : "开启本地历史？",
                "仅保存域名，网络层无法区分无痕访问。",
                "确定",
                () => save({ ...p, history: !p.history }),
              )
            }
          >
            {p.history ? "关闭历史" : "开启历史"}
          </button>
          <button onClick={() => change("clearHistory", {}, "历史已清空")}>
            立即清空
          </button>
        </Setting>
        <Setting
          name="退出 Winarter"
          description="完全退出将停止后台监控，解除本程序的动态保护，已加载的分流规则仍保留。"
        >
          <button onClick={() => frame("quit")}>仅退出界面</button>
          <button
            onClick={() =>
              confirm(
                "完全退出？",
                "后台监控、系统保护和扩展联动将停止。" +
                  (state.bypassPort || state.bypassCount
                    ? "独立直连中的连接也会中断。游戏进行中请仅退出界面。"
                    : ""),
                "完全退出",
                () => frame("shutdown"),
              )
            }
          >
            完全退出
          </button>
        </Setting>
      </section>
    </>
  );
}
export function Monitor() {
  const { state, query, navigate } = useApp();
  const [gamesOnly, setGamesOnly] = useState(false);
  const [path, setPath] = useState<"all" | "bypass" | "core">("all");
  const sites = siteIndex(state.policy.rules, state.platform);
  const q = siteQuery(query);
  const list = state.connections.filter(
    (c) =>
      (!gamesOnly || c.gameApp) &&
      (path === "all" ||
        (path === "bypass"
          ? c.bypass
          : !c.bypass && connectionDirection(c) === "direct")) &&
      (siteMatches(c.host, q) ||
        connectionText(c).includes(query.trim().toLowerCase())),
  );
  const traffic = useTrafficFilter(
    list.map((c) => ({
      r: appRule(state.policy.rules, flowApp(c), state.platform),
      website: sites.match(c.host, c.app),
      list: [c],
    })),
    () => {},
    "monitor",
  );
  return (
    <>
      <div className="heading">
        <h1>网络监控</h1>
        <small>{state.connectionCount} 条活跃连接</small>
        {(state.policy.bypassClash ||
          !!state.bypassCount ||
          path !== "all") && (
          <select
            value={path}
            aria-label="直连路径"
            onChange={(e) => setPath(e.target.value as typeof path)}
          >
            <option value="all">全部路径</option>
            <option value="bypass">绕过 Clash</option>
            <option value="core">经 Clash 直连</option>
          </select>
        )}
        {(gamesOnly || state.accelerators?.some((p) => p.running)) && (
          <>
            <button
              aria-pressed={gamesOnly}
              onClick={() => setGamesOnly((v) => !v)}
            >
              仅加速流量
            </button>
            <button className="link" onClick={() => navigate("游戏加速")}>
              游戏端口 ›
            </button>
          </>
        )}
        <span className="push flex">
          <ArrowDown size={16} />
          {size(state.speed[0])}/s <ArrowUp size={16} />
          {size(state.speed[1])}/s
        </span>
      </div>
      <Trend />
      {traffic.controls}
      <p className="muted">
        {state.policy.bypassClash || !!state.bypassCount
          ? "绕过 Clash 的连接由 Winarter 保持。经 Clash 直连的连接会随内核退出而中断。"
          : "仅显示内核观察到的连接。"}{" "}
        最多展示 1000 条。短连接可能未被采集。
      </p>
      <section className="monitor">
        <div className="header">
          <span>应用</span>
          <span>目标域名</span>
          <span>连接路径</span>
          <span>下载</span>
          <span>上传</span>
        </div>
        {traffic.filtered.map(({ list: [c] }) => (
          <div key={c.id}>
            <span
              title={
                c.gameApp
                  ? c.gameApp + " · 由 " + (c.relayApp || c.app) + " 转接"
                  : c.app
              }
            >
              {c.gameName || base(c.app) || "未知应用"}
              {c.gameApp && (
                <small className="relayDetail">{c.accelerator}</small>
              )}
            </span>
            <span title={c.host ? siteName(c.host) + " · " + c.host : ""}>
              {c.host || "域名未知"}
              {portText(c) && (
                <small className="relayDetail">{portText(c)}</small>
              )}
            </span>
            <span title={c.chain?.join(" ← ")}>
              {connectionDirection(c) === "direct"
                ? route(c)
                : (connectionDirection(c) === "proxy" ? "代理 · " : "") +
                  (c.chain?.join(" ← ") || "未识别")}
            </span>
            <span>{size(c.download)}</span>
            <span>{size(c.upload)}</span>
          </div>
        ))}
        {!traffic.filtered.length && (
          <div className="empty">
            {gamesOnly
              ? "Clash 暂未观测到匹配的加速流量。可在游戏加速中查看本机端口。"
              : "暂无匹配连接"}
          </div>
        )}
      </section>
    </>
  );
}
