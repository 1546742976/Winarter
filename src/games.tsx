import { useState } from "react";
import { rpc } from "./api";
import {
  ArrowRight,
  ChevronRight,
  Gamepad2,
  Network,
  Route,
  Cable,
  Plus,
  RefreshCw,
} from "lucide-react";
import { useApp } from "./store";
import {
  appRule,
  base,
  eq,
  fresh,
  label,
  size,
  trafficLabel,
  type Accelerator,
  type GameSession,
} from "./types";
import {
  gameText,
  gameTraffic,
  sameApp,
  choices,
  gameLibrary,
  clientPath,
} from "./gameFlows";
import { GameRow } from "./gameLibrary";

export function GameHint({ app }: { app: string }) {
  const { state, navigate } = useApp();
  const d = state.accelerators?.find(
    (p) => sameApp(p.app, app) || p.games.some((g) => sameApp(g.app, app)),
  );
  if (!d) {
    const item = state.gameLibrary?.find((g) => sameApp(g.app, app));
    if (!item) return null;
    return (
      <button
        className="gameHint"
        onClick={() => navigate("游戏加速", item.name)}
      >
        <Gamepad2 size={18} />
        游戏直连或加速
        <ChevronRight size={15} />
      </button>
    );
  }
  const g = d.games.find((g) => sameApp(g.app, app));
  const hint = g
    ? d.name +
      " · " +
      (g.ports.length
        ? g.ports.map((p) => p.network.toUpperCase() + " " + p.port).join(" / ")
        : "本地转接")
    : d.games.length
      ? d.games.map((x) => x.name).join("、")
      : d.running
        ? "等待游戏连接"
        : "未启动";
  return (
    <button
      className="gameHint"
      onClick={() => navigate("游戏加速", g?.name || d.name)}
    >
      <Gamepad2 size={18} />
      <span>
        游戏加速<small>{hint}</small>
      </span>
      <ChevronRight className="push" size={15} />
    </button>
  );
}

function GameCard({
  device: d,
  game: g,
}: {
  device: Accelerator;
  game: GameSession;
}) {
  const { state, navigate, edit, confirm, upsert } = useApp();
  const rules = state.policy.rules;
  const r = appRule(rules, g.app);
  const disabled = rules.find(
    (x) => x.disabled && !x.domain && sameApp(x.app, g.app),
  );
  const acceleratorRule = appRule(rules, d.app);
  const clientRule = appRule(rules, clientPath(d));
  const coexist =
    acceleratorRule?.acceleratorBypass ||
    (!acceleratorRule &&
      clientRule?.acceleratorBypass &&
      state.gameRoutes?.includes(clientRule.id));
  const forwarded = gameTraffic(state.connections, d, g);
  const wrongClient =
    !!r?.accelerator &&
    !eq(r.accelerator, clientPath(d)) &&
    !eq(r.accelerator, d.app);
  const ambiguous =
    d.ambiguous ||
    (state.accelerators || []).filter(
      (p) => p.running && p.games.some((item) => sameApp(item.app, g.app)),
    ).length > 1;
  const loaded =
    !!r && !wrongClient && !ambiguous && !!state.gameRoutes?.includes(r.id);
  const canFollow =
    g.ports.length > 0 &&
    !ambiguous &&
    !wrongClient &&
    !acceleratorRule &&
    !coexist &&
    r?.gameMode !== "direct";
  const status = coexist
    ? state.applied && !state.processOff
      ? "Clash 共存 · 加速器直连"
      : state.online
        ? "共存已保存，等待 Clash 进程匹配"
        : "加速器独立运行 · 共存已保存"
    : loaded
      ? "已加载到 Clash"
      : acceleratorRule
        ? "加速器有独立规则，保留原设置"
        : r?.gameMode === "direct"
          ? "仍在转接，请在加速器停止本游戏"
          : wrongClient
            ? "当前转接与所选加速器不一致"
            : ambiguous
              ? "归属不唯一，已暂停同步"
              : !g.ports.length
                ? "仅确认本地转接"
                : !r
                  ? "尚未设置游戏规则"
                  : !r.gamePorts
                    ? "仅统计端口"
                    : state.processOff
                      ? "请启用 Clash 进程匹配"
                      : !state.applied
                        ? "等待接入规则模式"
                        : "等待端口同步";
  const ports = g.ports
    .map((p) => p.network.toUpperCase() + " " + p.port)
    .join("、");
  function setFollow() {
    if (!r) return;
    if (r.gamePorts) {
      upsert({ ...r, gamePorts: false });
      return;
    }
    confirm(
      "让加速端口跟随游戏规则？",
      <>
        <p>
          {g.name} 匹配「{label(r)}」。当前仅为 {base(d.app)} 的 {ports}{" "}
          添加临时规则。
        </p>
        <p>
          下次加速会重新检测。游戏退出后自动撤销临时规则，只记住这个开关。切换时会重载
          Clash 配置，建议在对局结束后操作。
        </p>
      </>,
      "开启跟随",
      () => upsert({ ...r, gamePorts: true }),
    );
  }
  return (
    <article className="panel gameCard">
      <div className="gameTitle flex">
        <span className="gameSymbol">
          <Gamepad2 size={24} />
        </span>
        <div>
          <h2>
            {g.name} · {d.name}
          </h2>
          <small title={g.app}>
            {base(g.app)}
            {g.instance && d.ambiguous && " · PID " + g.instance.split("-")[0]}
          </small>
        </div>
        <button
          className="link push"
          onClick={() => navigate("应用管理", g.app)}
        >
          应用详情
          <ChevronRight size={15} />
        </button>
      </div>
      <div className="gameMap">
        <section>
          <h3>
            <Cable size={16} />
            本地转接
          </h3>
          <p>
            游戏端口 <ArrowRight size={14} /> {d.name}
          </p>
          {g.links.slice(0, 3).map((l) => (
            <div
              className="pair"
              key={
                l.network +
                l.family +
                "-" +
                l.gamePort +
                "-" +
                l.acceleratorPort
              }
            >
              <b>{l.network.toUpperCase()}</b>
              {l.gamePort}
              <ArrowRight size={16} />
              {l.acceleratorPort}
            </div>
          ))}
          {g.links.length > 3 && (
            <details>
              <summary>另有 {g.links.length - 3} 条转接</summary>
              {g.links.slice(3).map((l) => (
                <p
                  key={
                    l.network +
                    l.family +
                    "-" +
                    l.gamePort +
                    "-" +
                    l.acceleratorPort
                  }
                >
                  {l.network.toUpperCase()} {l.gamePort} → {l.acceleratorPort}
                </p>
              ))}
            </details>
          )}
          {!g.links.length && <p>未观测到本机转接</p>}
        </section>
        <section>
          <h3>
            <Network size={16} />
            节点端口
          </h3>
          <p title={d.app}>{base(d.app)} 发往加速节点</p>
          {g.ports.map((p) => (
            <div className="pair" key={p.network + p.port}>
              <b>{p.network.toUpperCase()}</b>
              {p.port}
              <small>{p.active ? "已观测" : "配置值"}</small>
            </div>
          ))}
          {!g.ports.length && <p>暂无可确认的节点端口</p>}
        </section>
        <section>
          <h3>
            <Route size={16} />
            Clash 加速流量
          </h3>
          <p>
            {forwarded.length
              ? forwarded.length + " 条连接 · " + trafficLabel(forwarded)
              : "暂无匹配的加速连接"}
          </p>
          {forwarded.length > 0 ? (
            <>
              <div className="pair">
                {size(forwarded.reduce((n, c) => n + c.upload + c.download, 0))}
              </div>
              <button
                className="link"
                onClick={() => navigate("网络监控", g.name)}
              >
                查看流量
                <ChevronRight size={14} />
              </button>
            </>
          ) : (
            <small>加速器可以绕过 Clash，此处仅统计内核可见的连接。</small>
          )}
        </section>
      </div>
      <div className="gameControls flex wrap">
        <div>
          <h3>
            {r?.gameMode === "accelerate" ? "Clash 规则" : "游戏规则"} ·{" "}
            {label(r)}
          </h3>
          <small>{status}</small>
        </div>
        <div className="flex wrap push">
          <button
            onClick={() =>
              edit(r || disabled || { ...fresh("", g.app), action: "direct" })
            }
          >
            {r ? "编辑游戏规则" : "设置游戏规则"}
          </button>
          {r && !coexist && (canFollow || r.gamePorts) && (
            <button aria-pressed={!!r.gamePorts} onClick={setFollow}>
              {r.gamePorts ? "关闭端口跟随" : "端口跟随游戏规则"}
            </button>
          )}
        </div>
      </div>
    </article>
  );
}

function ClientRouting({ client }: { client: Accelerator }) {
  const { state, edit, confirm, save } = useApp();
  const path = clientPath(client);
  const rules = state.policy.rules;
  const current = appRule(rules, path);
  const managed = rules.find(
    (r) => r.acceleratorBypass && !r.domain && eq(r.app, path),
  );
  const on = !!managed && current === managed;
  const canSelect = /^[a-z]:[\\/]/i.test(path);
  const effective = on && state.applied && !state.processOff;
  const hasEngines = effective && state.gameRoutes?.includes(managed.id);
  const conflict = !!current && !on;
  function toggle() {
    if (current && conflict) return edit(current);
    const next = managed
      ? { ...managed, disabled: false }
      : {
          ...fresh("", path),
          action: "direct" as const,
          acceleratorBypass: true,
        };
    const keep = rules.filter((r) => r.id !== next.id);
    confirm(
      (on ? "关闭" : "开启") + client.name + "的 Clash 共存？",
      <>
        <p>
          {on
            ? "移除本次共存的直连规则，保留游戏设置和其他应用的规则。"
            : "该加速器和确认属于它的转接进程将使用直连，包含登录和更新流量。游戏请单独选择「加速」，其他应用仍按原规则分流。"}
        </p>
        <p className="wrapPath">{path}</p>
        <p>
          会保留高优先级网站规则和已有进程规则。
          {state.online && state.linked
            ? "保存时会重载 Clash，建议在对局结束后操作。"
            : "设置先保存在本机，无需启动 Clash。"}
        </p>
      </>,
      on ? "关闭共存" : "开启共存",
      () =>
        save({
          ...state.policy,
          rules: on
            ? keep
            : managed
              ? rules.map((r) => (r.id === next.id ? next : r))
              : [...rules, next],
        }),
    );
  }
  return (
    <div className="chip clientRouting" title={path}>
      <i className={client.running ? "active" : ""} />
      <span>{client.name}</span>
      <small>{client.running ? "运行中" : "已安装"}</small>
      <button
        className="clientSwitch"
        disabled={!canSelect}
        aria-label={client.name + " Clash 共存"}
        aria-pressed={on}
        title={
          !canSelect
            ? "未获取加速器完整路径"
            : conflict
              ? "已有独立规则，点击查看"
              : on
                ? "关闭共存"
                : "让加速器直连，保留其他代理规则"
        }
        onClick={toggle}
      >
        {conflict
          ? "已有" + label(current)
          : on
            ? effective
              ? hasEngines
                ? "共存 · 含转接"
                : "共存已开启"
              : "共存已保存"
            : "Clash 共存"}
      </button>
    </div>
  );
}

export function Games() {
  const { state, query, navigate, run, tell } = useApp();
  const [source, setSource] = useState("");
  const all = state.accelerators || [];
  const clients = choices(all);
  const q = query.trim().toLowerCase();
  const games = gameLibrary(state);
  const sources = Array.from(new Set(games.map((g) => g.source))).sort((a, b) =>
    a.localeCompare(b, "zh-CN"),
  );
  const selected = sources.includes(source) ? source : "";
  const library = games.filter(
    (game) =>
      (!selected || game.source === selected) &&
      (!q ||
        [game.name, game.app, game.source]
          .join(" ")
          .toLowerCase()
          .includes(q) ||
        all.some((d) =>
          d.games.some(
            (g) => sameApp(g.app, game.app) && gameText(d, g).includes(q),
          ),
        ) ||
        clients.some((d) => gameText(d).includes(q))),
  );
  // Search controls visibility only. The old worker needs all sibling
  // sessions to attribute a connection to a unique local port pair.
  const list = all
    .map((d) => ({
      device: d,
      visible: d.games.filter(
        (g) =>
          (!selected || library.some((x) => sameApp(x.app, g.app))) &&
          gameText(d, g).includes(q),
      ),
    }))
    .filter(({ visible }) => visible.length);
  const count = all.reduce((n, d) => n + d.games.length, 0);
  const running = all.some((d) => d.running);
  function updateLibrary(add: boolean) {
    run(async () => {
      const app = add ? await rpc<string | null>("pick") : null;
      if (add && !app) return;
      if (
        app &&
        games.some(
          (g) => eq(g.app, app) && !["运行进程", "已设置"].includes(g.source),
        )
      ) {
        setSource("");
        navigate("游戏加速", app);
        tell("已在游戏库中");
        return;
      }
      await rpc("gameLibrary", { action: add ? "add" : "refresh", app });
      setSource("");
      if (add) navigate("游戏加速");
      tell(
        add ? "已加入游戏库，原分流规则已保留" : "正在重新扫描本机游戏和加速器",
      );
    });
  }
  return (
    <div className="games">
      <div className="heading">
        <h1>游戏加速</h1>
        <small>
          {library.length} 款游戏 · {clients.length} 款加速器 · {count} 个转接
        </small>
        {state.platform === "windows" && (
          <div className="push flex gameTools">
            <select
              value={selected}
              aria-label="游戏来源"
              onChange={(e) => setSource(e.target.value)}
            >
              <option value="">全部来源</option>
              {sources.map((s) => (
                <option key={s} value={s}>
                  {s}
                </option>
              ))}
            </select>
            <button
              title="重新扫描游戏和加速器"
              aria-label="重新扫描游戏"
              onClick={() => updateLibrary(false)}
            >
              <RefreshCw size={16} />
            </button>
            <button className="primary" onClick={() => updateLibrary(true)}>
              <Plus size={16} />
              添加游戏
            </button>
          </div>
        )}
      </div>
      <p className="muted gameExplain" data-testid="client-status">
        {state.online
          ? running
            ? "Clash 和加速器均在运行。加速器退出后，游戏保留直连规则。"
            : "仅 Clash 在线。无需开启加速器，直连规则照常保留。"
          : running
            ? "加速器独立运行。可直接选择游戏，无需开启 Clash。"
            : "未检测到正在运行的 Clash 和加速器。可先设置游戏线路。"}
      </p>
      {state.gameError && (
        <div className="note" role="status">
          端口同步异常 · {state.gameError}
        </div>
      )}
      {!!state.unresolvedGames?.length && (
        <div className="note" role="status">
          Epic 清单只提供了辅助程序。请用「添加游戏」选择主程序。
          <span>{state.unresolvedGames.join("、")}</span>
        </div>
      )}
      {clients.length > 0 && (
        <div className="flex wrap installedClients">
          {clients.map((d) => (
            <ClientRouting key={clientPath(d)} client={d} />
          ))}
        </div>
      )}
      {!!library.length && (
        <div className="panel gamePicker">
          <div className="gameRowMain gameRowHead">
            <span>游戏</span>
            <span>检测状态</span>
            <span>加速器</span>
            <span>选择线路</span>
          </div>
          {library.map((game) => (
            <GameRow key={game.app} game={game} clients={clients} />
          ))}
        </div>
      )}
      {!!library.length && (
        <p className="muted gameExplain">
          选择「加速」让游戏在 Clash 中直连，再由加速器接管。开启「Clash
          共存」可让加速器本身也走直连。检测状态显示实际转接。
        </p>
      )}
      {!library.length && (
        <section className="panel gameEmpty">
          <Gamepad2 size={34} />
          <h2>{q ? "没有匹配的游戏或端口" : "等待检测游戏"}</h2>
          <p>
            {q
              ? "可以搜索游戏名、进程、加速器或端口号。"
              : "自动识别 WeGame、Riot、Steam、Epic 等游戏库和运行中的游戏。也可以点「添加游戏」选择游戏主程序。"}
          </p>
          {q && <button onClick={() => navigate("游戏加速")}>清除搜索</button>}
        </section>
      )}
      {list.map(({ device: d, visible }, i) => (
        <section className="gameDevice" key={d.app + i}>
          {d.ambiguous && (
            <p className="note">
              多个游戏或加速进程同时使用这条线路。仅列出可核对的本机端口，未分配共享节点流量。
            </p>
          )}
          {visible.map((g, i) => (
            <GameCard key={g.instance || g.app + i} device={d} game={g} />
          ))}
        </section>
      ))}
      {count > 0 && (
        <p className="muted gameFoot">
          本地转接按进程和端口核对。仅在能确认对应游戏时同步节点端口。“配置值”表示尚未观测到该目标连接。
        </p>
      )}
    </div>
  );
}
