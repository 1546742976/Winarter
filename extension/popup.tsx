import { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { web, safari } from "./api";
import { normalizeSite, fresh, label, base, type Rule } from "../src/types";
import { siteName } from "../src/sites";
type Info = {
  site: string;
  applied: boolean;
  rev: number;
  exe: string;
  browserPath?: string | null;
  pathLimited?: boolean;
  conflict?: boolean;
  rule: Rule | null;
  editable: Rule | null;
  actual: string[][];
  targets: string[];
  defaultProxy: string;
  error?: string;
  warnings: number;
};
function Popup() {
  const [info, setInfo] = useState<Info>(),
    [status, notify] = useState(""),
    [access, setAccess] = useState(false),
    [code, setCode] = useState(""),
    [pending, setPending] = useState(false),
    [conflict, setConflict] = useState<{ kind: string; change: Rule }>(),
    [rule, setRule] = useState<Rule>(() => fresh()),
    [browser, choose] = useState("");
  async function send(kind: string, patch?: Partial<Rule>, ignore = false) {
    setPending(true);
    setConflict(undefined);
    notify("");
    try {
      const [tab] = await web.tabs.query({
        active: true,
        currentWindow: true,
      });
      let domain = "";
      if (!["open", "clear"].includes(kind)) {
        if (!tab?.url || !/^https?:\/\//i.test(tab.url) || tab.incognito)
          throw Error("请先打开普通网页。");
        domain = normalizeSite(tab.url);
        if (kind !== "get" && domain !== info?.site)
          throw Error("标签已变化，请重新打开扩展。");
      }
      const change = { ...rule, ...patch, domain, disabled: false };
      const data: Info = await web.runtime.sendMessage({
        kind,
        domain,
        rev: info?.rev,
        rule: change,
        ignore,
      });
      if (data?.conflict) setConflict({ kind, change });
      if (data?.error) throw Error(data.error);
      if (kind === "open" || kind === "clear") {
        notify(
          kind === "open"
            ? "已请求打开桌面端"
            : "已清理当前阻断，后台仍可重新下发",
        );
        return;
      }
      setInfo(data);
      setRule(
        data.editable ??
          (data.rule?.domain
            ? {
                ...data.rule,
                id: crypto.randomUUID(),
                app: data.rule.app,
                domain,
              }
            : fresh(
                domain,
                data.rule?.automatic ? data.browserPath || data.exe : "",
              )),
      );
      if (kind !== "get")
        notify(
          data.applied ? "已加载，新连接将按规则分流" : "请检查 Clash 状态",
        );
    } catch (e) {
      notify(String(e).replace(/^Error: /, ""));
    } finally {
      setPending(false);
    }
  }
  useEffect(() => {
    send("get");
    web.permissions.contains({ permissions: ["tabs"] }).then(setAccess);
    web.storage.local
      .get("browser")
      .then((x) => choose(String(x.browser || "")));
  }, []);
  const disabled = !info?.applied || pending;
  return (
    <>
      <header>
        <b>Winarter</b>
        <button onClick={() => send("open")}>桌面端 ↗</button>
      </header>
      <h2>{info?.site || "当前网站"}</h2>
      {info?.site && siteName(info.site) !== info.site && (
        <p>所属网站　{siteName(info.site)}</p>
      )}
      {safari && !info && (
        <div>
          <p>在 Mac 桌面端「设置 → Safari 配对」获取配对码。</p>
          <div className="buttons">
            <input
              type="password"
              autoComplete="off"
              placeholder="本机配对码"
              value={code}
              onChange={(ev) => setCode(ev.target.value)}
            />
            <button
              disabled={!code.trim() || pending}
              onClick={async () => {
                try {
                  const reply = await web.runtime.sendMessage({
                    kind: "pair",
                    code: code.trim(),
                  });
                  if (!reply?.ok) throw Error(reply?.error || "配对失败");
                  setCode("");
                  await send("get");
                } catch (e) {
                  notify(String(e));
                }
              }}
            >
              配对
            </button>
          </div>
        </div>
      )}
      {info && !conflict && (
        <>
          <p>
            命中策略　{info.rule ? label(info.rule) : "Clash 原规则"}{" "}
            {info.rule?.automatic && " · Edge 自动分流"}
            {info.rule?.domain && info.rule.domain !== info.site
              ? " · 继承 " + info.rule.domain
              : ""}
          </p>
          <p>实际连接　{info.actual[0]?.join(" ← ") || "未观察到"}</p>
          {info.pathLimited && (
            <p>
              未确认安装目录。只显示和保护全局及同名浏览器规则，路径例外请在桌面端核对。
            </p>
          )}
          {!!info.warnings && (
            <p>有 {info.warnings} 条规则使用备用策略，请在桌面端查看。</p>
          )}
          {info.editable && info.editable.id !== info.rule?.id && (
            <p>当前设置被更高优先级的规则覆盖。</p>
          )}
          {!info.applied && <p>请在桌面端接入 Clash。</p>}
          <div className="buttons">
            {(["proxy", "direct", "follow"] as const).map((k, i) => (
              <button
                disabled={disabled}
                aria-pressed={info.rule?.action === k}
                key={k}
                onClick={() => send("set", { action: k })}
              >
                {["代理", "直连", "跟随 Clash"][i]}
              </button>
            ))}
          </div>
          <label>
            生效范围
            <select
              value={rule.app}
              onChange={(e) => setRule({ ...rule, app: e.target.value })}
            >
              <option value="">所有应用</option>
              <option value={info.exe}>全部同名浏览器 · {info.exe}</option>
              {info.browserPath && (
                <option value={info.browserPath}>
                  当前安装目录 · {info.browserPath}
                </option>
              )}
              {rule.app &&
                rule.app !== info.exe &&
                rule.app !== info.browserPath && (
                  <option value={rule.app}>{base(rule.app)}</option>
                )}
            </select>
          </label>
          <label>
            <input
              type="checkbox"
              checked={!rule.exact}
              onChange={(e) => setRule({ ...rule, exact: !e.target.checked })}
            />
            包含子域名
          </label>
          <label>
            节点 / 策略组
            <select
              value={rule.action === "named" ? rule.target : ""}
              onChange={(e) =>
                setRule({ ...rule, target: e.target.value, action: "named" })
              }
            >
              <option value="" disabled>
                选择策略组或节点
              </option>
              {info.targets.map((n) => (
                <option key={n}>{n}</option>
              ))}
            </select>
          </label>
          <label>
            备用策略
            <select
              value={rule.backup}
              onChange={(e) => setRule({ ...rule, backup: e.target.value })}
            >
              <option value="">按默认顺序</option>
              {info.targets.map((n) => (
                <option key={n}>{n}</option>
              ))}
            </select>
          </label>
          <div className="buttons">
            <button disabled={disabled} onClick={() => send("set")}>
              保存设置
            </button>
            <button
              disabled={disabled || !info.editable}
              onClick={() => send("remove")}
            >
              取消设置
            </button>
          </div>
        </>
      )}
      {status && <div role="status">{status}</div>}
      {conflict && (
        <div className="buttons">
          <button
            onClick={() => {
              setConflict(undefined);
              notify("");
            }}
          >
            取消
          </button>
          <button onClick={() => send(conflict.kind, conflict.change, true)}>
            忽略并保存
          </button>
        </div>
      )}
      <footer>
        <label>
          <input
            type="checkbox"
            checked={access}
            onChange={async (e) => {
              try {
                if (e.target.checked)
                  setAccess(
                    await web.permissions.request({ permissions: ["tabs"] }),
                  );
                else if (
                  await web.permissions.remove({ permissions: ["tabs"] })
                )
                  setAccess(false);
              } catch {
                notify("请在浏览器设置中检查权限");
              }
            }}
          />
          共享普通标签页域名给桌面端
        </label>
        <details>
          <summary>更多选项</summary>
          {!safari && (
            <label>
              浏览器识别
              <select
                value={browser}
                onChange={async (e) => {
                  const name = e.target.value;
                  await web.storage.local.set({ browser: name });
                  choose(name);
                  await send("get");
                }}
              >
                {[
                  "",
                  "chrome",
                  "chromium",
                  "edge",
                  "firefox",
                  "brave",
                  "opera",
                  "vivaldi",
                  "safari",
                ].map((n) => (
                  <option key={n} value={n}>
                    {n || "自动"}
                  </option>
                ))}
              </select>
            </label>
          )}
          <button onClick={() => send("clear")}>解除扩展残留阻断</button>
        </details>
      </footer>
    </>
  );
}
createRoot(document.getElementById("root")!).render(<Popup />);
