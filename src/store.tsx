import {
  createContext,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { rpc } from "./api";
import { detectedApps } from "./gameFlows";
import {
  base,
  blank,
  normalizeSite,
  proxyRetryMessage,
  type Policy,
  type Rule,
  type AppInfo,
  type State,
  type Conflict,
} from "./types";
export const pages = [
  "网络概览",
  "应用管理",
  "网站管理",
  "规则管理",
  "网络监控",
  "游戏加速",
  "安全保护",
  "设置",
] as const;
export type Page = (typeof pages)[number];
type Preview = { policy: Policy; conflicts: Conflict[]; preferences: boolean };
export type Prompt = {
  title: string;
  body: ReactNode;
  buttons: { text: string; go: () => void }[];
};
function useController() {
  const [state, setState] = useState(blank),
    [scanned, setApps] = useState<AppInfo[]>([]),
    [samples, setSamples] = useState<number[][]>([]);
  const apps = useMemo(
    () => detectedApps(scanned, state.accelerators, state.gameLibrary),
    [scanned, state.accelerators, state.gameLibrary],
  );
  const [page, setPage] = useState<Page>("网络概览"),
    [query, setQuery] = useState(""),
    [editor, setEditor] = useState<Rule | null>(null),
    [prompt, setPrompt] = useState<Prompt | null>(null);
  const [toast, tell] = useState(""),
    [error, setError] = useState(""),
    [busy, setBusy] = useState(false),
    [retryingProxy, setRetryingProxy] = useState(false),
    [loadingApps, setLoadingApps] = useState(true);
  const writing = useRef(false),
    polling = useRef(0),
    scanning = useRef(false),
    sequence = useRef(0),
    editRev = useRef(0);
  const edit = (r: Rule | null) => {
    editRev.current = state.rev;
    setEditor(r);
  };
  const navigate = (p: Page, filter = "") => {
    setQuery(filter);
    setPage(p);
  };
  const say = (e: unknown) => tell(String(e));
  const refresh = async (force = false) => {
    if ((polling.current && !force) || writing.current) return;
    // A manual check supersedes an in-flight background snapshot.
    if (force) sequence.current++;
    polling.current++;
    const seq = sequence.current;
    try {
      const s = await rpc<State>(force ? "refresh" : "state");
      if (seq !== sequence.current) return;
      setState(s);
      setError("");
      setSamples((prev) => [...prev.slice(-59), s.speed]);
    } catch (e) {
      if (seq === sequence.current) setError(String(e));
    } finally {
      polling.current--;
    }
  };
  const scan = async () => {
    if (scanning.current) return;
    scanning.current = true;
    try {
      setApps(await rpc<AppInfo[]>("apps"));
    } catch (e) {
      say(e);
    } finally {
      scanning.current = false;
      setLoadingApps(false);
    }
  };
  useEffect(() => {
    refresh();
    scan();
    const a = setInterval(() => refresh(), 1100),
      b = setInterval(() => {
        if (!document.hidden) scan();
      }, 12000);
    return () => {
      clearInterval(a);
      clearInterval(b);
    };
  }, []);
  useEffect(() => {
    if (toast) {
      const id = setTimeout(() => tell(""), 5200);
      return () => clearTimeout(id);
    }
  }, [toast]);
  async function run(cb: () => Promise<void>) {
    if (writing.current) return;
    sequence.current++;
    writing.current = true;
    setBusy(true);
    tell("");
    try {
      await cb();
    } catch (e) {
      say(e);
    } finally {
      writing.current = false;
      setBusy(false);
    }
  }
  function confirm(
    title: string,
    body: ReactNode,
    text: string,
    go: () => void,
  ) {
    setPrompt({ title, body, buttons: [{ text, go }] });
  }
  function change(op: string, fields: object = {}, msg = "已更新") {
    return run(async () => {
      const s = await rpc<State>(op, { rev: state.rev, ...fields });
      setState(s);
      tell(msg);
      if (op === "link" && s.policy.protect && s.guard === "未安装保护服务") {
        confirm(
          "已接入，系统保护还未安装",
          "要在 Clash 停止时保护指定应用，请在安全保护页安装 Windows 服务。安装时需要管理员授权。",
          "前往安全保护",
          () => navigate("安全保护"),
        );
      }
    });
  }
  function save(
    policy: Policy,
    fix = false,
    rev = state.rev,
    after?: (saved: State) => Promise<void>,
  ) {
    return run(async () => {
      const preview = await rpc<Preview>("preview", { policy, rev, fix });
      const commit = async (next: Policy) => {
        const s = await rpc<State>("save", { policy: next, rev, ignore: true });
        setState(s);
        setEditor(null);
        tell(
          preview.preferences
            ? "偏好设置已更新"
            : s.applied
              ? "规则已加载 · 新连接按新规则分流"
              : s.pendingSync
                ? "已保存到本地 · Clash 恢复后自动同步"
                : s.linked
                  ? "规则已保存，请检查内核状态"
                  : "已保存到本地 · 在设置中接入 Clash 后生效",
        );
        if (after) await after(s);
      };
      if (preview.conflicts.length) {
        const { index, by } = preview.conflicts[0],
          rules = preview.policy.rules;
        const name = (r: Rule) => [r.domain, r.app].filter(Boolean).join(" · ");
        setPrompt({
          title: "发现 " + preview.conflicts.length + " 处规则冲突",
          body: (
            <>
              <p>
                第 {by + 1} 条「{name(rules[by])}」会覆盖第 {index + 1} 条「
                {name(rules[index])}」。后者无法命中。
              </p>
              <p>一键修复会把更具体的规则提前，停用重复条件并保留手动顺序。</p>
            </>
          ),
          buttons: [
            { text: "忽略并保存", go: () => run(() => commit(preview.policy)) },
            {
              text: "一键修复",
              go: () => save(preview.policy, true, rev, after),
            },
          ],
        });
      } else await commit(preview.policy);
    });
  }
  function upsert(
    input: Rule,
    fromEditor = false,
    after?: (saved: State) => Promise<void>,
  ) {
    try {
      const r = {
        ...input,
        app: input.app.trim(),
        domain: normalizeSite(input.domain),
      };
      if (!r.domain && !r.app) throw Error("请选择应用或填写网站");
      const rules = [...state.policy.rules];
      const i = rules.findIndex((x) => x.id === r.id);
      if (i < 0) rules.push(r);
      else rules[i] = r;
      return save(
        { ...state.policy, rules },
        false,
        fromEditor ? editRev.current : state.rev,
        after,
      );
    } catch (e) {
      say(e);
    }
  }
  function remove(r: Rule) {
    const shared = r.app && r.app === base(r.app);
    confirm(
      shared ? "取消全部同名程序的设置？" : "取消这条设置？",
      shared
        ? "此操作会取消所有名为 " +
            r.app +
            " 的程序共用的这条规则，保留各安装目录的单独设置。"
        : "其他应用或网站规则仍可生效。选择“跟随 Clash”则会保留一个例外。",
      "取消设置",
      () =>
        save(
          {
            ...state.policy,
            rules: state.policy.rules.filter((x) => x.id !== r.id),
          },
          false,
          editor ? editRev.current : state.rev,
        ),
    );
  }
  function retryProxy() {
    return run(async () => {
      setRetryingProxy(true);
      try {
        const next = await rpc<State>("retryProxy");
        setState(next);
        setError("");
        tell(proxyRetryMessage(next));
      } finally {
        setRetryingProxy(false);
      }
    });
  }
  function reconnect(r: Rule) {
    confirm(
      "立即重连？",
      "将断开匹配这条规则的当前连接，下载或通话可能中断。应用需要自行重试。",
      "断开匹配连接",
      () =>
        run(async () => {
          const { closed } = await rpc<{ closed: number }>("reconnect", {
            id: r.id,
          });
          tell("已断开 " + closed + " 条连接，由应用重新连接");
        }),
    );
  }
  return {
    state,
    apps,
    loadingApps,
    samples,
    page,
    navigate,
    query,
    setQuery,
    editor,
    edit,
    prompt,
    setPrompt,
    toast,
    tell,
    say,
    error,
    busy,
    refresh,
    scan,
    run,
    confirm,
    change,
    save,
    upsert,
    remove,
    reconnect,
    retryProxy,
    retryingProxy,
  };
}
const Store = createContext<ReturnType<typeof useController> | null>(null);
export const useApp = () => useContext(Store)!;
export function Provider({ children }: { children: ReactNode }) {
  return <Store.Provider value={useController()}>{children}</Store.Provider>;
}
