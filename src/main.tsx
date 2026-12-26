import { useEffect, useRef, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import {
  House,
  LayoutGrid,
  Globe,
  SlidersHorizontal,
  Activity,
  Gamepad2,
  Shield,
  Settings,
  Search,
  Minus,
  Square,
  X,
  ChevronRight,
  LoaderCircle,
  TriangleAlert,
} from "lucide-react";
import { Provider, pages, useApp } from "./store";
import { Dashboard } from "./dashboard";
import { Manage, RuleList, Editor } from "./manage";
import { Monitor, Options } from "./settings";
import { Games } from "./games";
import { frame } from "./api";
import { base } from "./types";
import { siteName, siteResults } from "./sites";
import "./style.css";
const icons = [
  House,
  LayoutGrid,
  Globe,
  SlidersHorizontal,
  Activity,
  Gamepad2,
  Shield,
  Settings,
];
function Modal({
  close,
  children,
}: {
  close: () => void;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const current = document.activeElement as HTMLElement;
    const modal = ref.current;
    if (modal && !modal.contains(current))
      modal.querySelector<HTMLElement>("input,button")?.focus();
    return () => current?.focus();
  }, []);
  return (
    <div
      className="backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) close();
      }}
    >
      <div
        className="dialog"
        role="dialog"
        aria-modal="true"
        ref={ref}
        onKeyDown={(e) => {
          if (e.key !== "Tab") return;
          const fields = ref.current?.querySelectorAll<HTMLElement>(
            "input,button:not(:disabled),select",
          );
          if (!fields?.length) return;
          const a = fields[0],
            b = fields[fields.length - 1];
          if (e.shiftKey && document.activeElement === a) {
            b.focus();
            e.preventDefault();
          } else if (!e.shiftKey && document.activeElement === b) {
            a.focus();
            e.preventDefault();
          }
        }}
      >
        <button className="close" aria-label="关闭" onClick={close}>
          <X size={17} />
        </button>
        {children}
      </div>
    </div>
  );
}
function App() {
  const {
    page,
    state,
    navigate,
    query,
    setQuery,
    apps,
    editor,
    edit,
    prompt,
    setPrompt,
    toast,
    tell,
    error,
    busy,
    refresh,
    retryProxy,
    retryingProxy,
  } = useApp();
  const search = useRef<HTMLInputElement>(null),
    main = useRef<HTMLElement>(null);
  const [focus, focused] = useState(false);
  useEffect(() => {
    main.current?.scrollTo(0, 0);
  }, [page]);
  useEffect(() => {
    function key(e: KeyboardEvent) {
      if (
        (e.ctrlKey || e.metaKey) &&
        e.key.toLowerCase() === "k" &&
        !editor &&
        !prompt
      ) {
        e.preventDefault();
        search.current?.focus();
        search.current?.select();
      } else if (e.key === "Escape") {
        if (prompt) setPrompt(null);
        else if (editor) edit(null);
        else {
          setQuery("");
          search.current?.blur();
        }
      }
    }
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [prompt, editor]);
  const q = query.trim().toLowerCase();
  const foundApps = apps
    .filter((a) => (a.name + " " + a.path).toLowerCase().includes(q))
    .slice(0, 4);
  const foundSites =
    focus && q
      ? siteResults(state.policy.rules.map((r) => r.domain).filter(Boolean), q)
      : [];
  const quick = (web: boolean, s: string) => {
    navigate(web ? "网站管理" : "应用管理", s);
    search.current?.blur();
  };
  const content =
    page === "网络概览" ? (
      <Dashboard />
    ) : page === "应用管理" || page === "网站管理" ? (
      <Manage key={page} sites={page === "网站管理"} />
    ) : page === "规则管理" ? (
      <RuleList />
    ) : page === "网络监控" ? (
      <Monitor />
    ) : page === "游戏加速" ? (
      <Games />
    ) : (
      <Options guard={page === "安全保护"} key={page} />
    );
  const current = state.applied
    ? "规则已加载"
    : state.pendingSync
      ? "待同步"
      : state.online
        ? "内核在线"
        : "Clash 离线";
  const badge = error ? "后台未连接" : current;
  return (
    <div className="shell">
      <nav>
        <div className="logo">
          <svg viewBox="0 0 40 40">
            <path
              d="M4 11 12 31 20 14 28 31 36 9"
              stroke="currentColor"
              fill="none"
              strokeWidth="4.5"
              strokeLinejoin="round"
              strokeLinecap="round"
            />
          </svg>
        </div>
        {pages.map((p, i) => {
          if (
            p === "游戏加速" &&
            state.platform &&
            state.platform !== "windows"
          )
            return null;
          const Icon = icons[i];
          return (
            <button
              key={p}
              aria-label={p}
              data-hint={p}
              aria-current={page === p ? "page" : undefined}
              onClick={() => navigate(p)}
            >
              <Icon size={22} strokeWidth={1.65} />
            </button>
          );
        })}
      </nav>
      <header
        onMouseDown={(e) => {
          if (e.button === 0 && e.target === e.currentTarget)
            frame(e.detail === 2 ? "max" : "drag");
        }}
      >
        <strong onMouseDown={() => frame("drag")}>Winarter</strong>
        <div className="search">
          <Search size={16} />
          <input
            ref={search}
            aria-label={
              page === "游戏加速" ? "搜索游戏、加速器或端口" : "搜索应用或域名"
            }
            placeholder={
              page === "游戏加速" ? "搜索游戏、加速器或端口" : "搜索应用或域名"
            }
            autoComplete="off"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onFocus={() => focused(true)}
            onBlur={() => focused(false)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && q) {
                if (
                  [
                    "应用管理",
                    "网站管理",
                    "规则管理",
                    "网络监控",
                    "游戏加速",
                  ].includes(page)
                )
                  search.current?.blur();
                else quick(!foundApps.length && !!foundSites.length, q);
              }
            }}
          />
          {query ? (
            <button
              className="link"
              aria-label="清空搜索"
              onClick={() => setQuery("")}
            >
              <X size={14} />
            </button>
          ) : (
            <kbd>Ctrl K</kbd>
          )}
          {focus && q && page !== "游戏加速" && (
            <div className="results" onMouseDown={(e) => e.preventDefault()}>
              {foundApps.map((a) => (
                <button key={a.path} onClick={() => quick(false, base(a.path))}>
                  <LayoutGrid size={15} />
                  {a.name}
                </button>
              ))}
              {foundSites.map((s) => (
                <button key={s} onClick={() => quick(true, s)}>
                  <Globe size={15} />
                  {siteName(s) === s ? s : siteName(s) + " · " + s}
                </button>
              ))}
              {!foundApps.length && !foundSites.length && (
                <small>未找到已知应用或域名</small>
              )}
            </div>
          )}
        </div>
        <button className="link status push" onClick={() => navigate("设置")}>
          <i className={state.online && !error ? "online" : ""} />
          {badge}
        </button>
        <button
          className="link protection"
          onClick={() => navigate("安全保护")}
        >
          <Shield size={15} />
          {state.guard}
        </button>
        <div className="window">
          {(
            [
              ["min", "最小化", Minus],
              ["max", "最大化或还原", Square],
              ["hide", "收起到托盘", X],
            ] as const
          ).map(([op, name, I]) => (
            <button
              key={op}
              aria-label={name}
              title={name}
              onClick={() => frame(op)}
            >
              <I size={op === "max" ? 14 : 18} />
            </button>
          ))}
        </div>
      </header>
      <main ref={main}>
        <div className="content">
          {error ? (
            <div className="note">
              <TriangleAlert size={17} />
              后台连接失败 · {error}
              <button className="push" disabled={busy} onClick={retryProxy}>
                {retryingProxy ? "重连中…" : "重新连接"}
              </button>
            </div>
          ) : !state.linked && page !== "设置" ? (
            <div className="note">
              {state.online
                ? "已连接 Clash Verge Rev · 本地规则尚未应用"
                : "本地编辑模式 · 正在等待 Clash Verge Rev 内核"}
              <button className="link push" onClick={() => navigate("设置")}>
                前往设置
                <ChevronRight size={14} />
              </button>
            </div>
          ) : state.linked && !state.online && page !== "设置" ? (
            <div className="note">
              {state.pendingSync
                ? "设置已保存在本机，Clash 恢复后自动同步。"
                : "Clash 离线，仍可使用加速器和编辑规则。"}
              {state.policy.bypassClash
                ? state.bypassStatus
                : state.policy.keepDirect && state.directStatus}
              <button className="link push" onClick={() => navigate("设置")}>
                查看设置
                <ChevronRight size={14} />
              </button>
            </div>
          ) : state.fault ? (
            <div className="note">
              <TriangleAlert size={17} />
              {state.fault}
              <button className="link push" onClick={() => refresh(true)}>
                重试
              </button>
            </div>
          ) : state.linked && !state.applied ? (
            <div className="note">
              尚未验证规则，请检查 Clash 是否处于规则模式。
            </div>
          ) : null}
          {state.historyFault && (
            <div className="note">
              本地历史读写失败，已暂停写入。请检查磁盘权限，再到设置中清空历史。
            </div>
          )}
          {state.online && state.processOff && (
            <div className="note">
              Clash
              已关闭进程识别，应用规则和限定应用的网站规则可能无法命中。请在
              Clash 开启进程匹配。
            </div>
          )}
          {!error &&
          state.applied &&
          !!state.blockedProxyRules &&
          page !== "网络概览" ? (
            <div className="note">
              <TriangleAlert size={17} />
              {state.blockedProxyRules} 条代理规则因没有可用节点而自动阻断
              <button className="push" disabled={busy} onClick={retryProxy}>
                {retryingProxy ? "检测中…" : "代理阻断重连"}
              </button>
              {page !== "规则管理" && (
                <button className="link" onClick={() => navigate("规则管理")}>
                  查看详情
                </button>
              )}
            </div>
          ) : (
            !error &&
            state.warnings.length > 0 &&
            page !== "规则管理" && (
              <button
                className="note wide"
                onClick={() => navigate("规则管理")}
              >
                {state.warnings[0]} · 查看详情
              </button>
            )
          )}
          {content}
        </div>
      </main>
      <datalist id="targets">
        {state.targets.map((t) => (
          <option key={t} value={t} />
        ))}
      </datalist>
      {editor && (
        <Modal close={() => edit(null)}>
          <Editor initial={editor} />
        </Modal>
      )}
      {prompt && (
        <Modal close={() => setPrompt(null)}>
          <h2>{prompt.title}</h2>
          <div className="message">{prompt.body}</div>
          <div className="actions">
            <button onClick={() => setPrompt(null)}>返回</button>
            {prompt.buttons.map(({ text, go }, i) => (
              <button
                key={text}
                className={i === prompt.buttons.length - 1 ? "primary" : ""}
                onClick={() => {
                  setPrompt(null);
                  go();
                }}
              >
                {text}
              </button>
            ))}
          </div>
        </Modal>
      )}
      {busy && (
        <div className="busy">
          <LoaderCircle />
          正在处理
        </div>
      )}
      {toast && (
        <button className="toast" role="status" onClick={() => tell("")}>
          {toast}
          <X size={15} />
        </button>
      )}
    </div>
  );
}
createRoot(document.getElementById("root")!).render(
  <Provider>
    <App />
  </Provider>,
);
