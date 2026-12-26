import { useEffect, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  ExternalLink,
  SlidersHorizontal,
} from "lucide-react";
import { useApp } from "./store";
import { rpc } from "./api";
import {
  appRule,
  base,
  eq,
  label,
  type Accelerator,
  type LibraryGame,
  type State,
} from "./types";
import { gameChoice, clientPath, gamePlan } from "./gameFlows";

type Kind = "start" | "stop";
type Bindings = { start: boolean; stop: boolean };
type Mode = "direct" | "accelerate";

function Shortcuts({
  game,
  device,
}: {
  game: LibraryGame;
  device: Accelerator;
}) {
  const { say, run, tell } = useApp();
  const [links, update] = useState<Bindings | null>(null);
  const client = clientPath(device);
  useEffect(() => {
    let valid = true;
    rpc<Bindings>("gameClient", { game: game.app, client, action: "status" })
      .then((v) => {
        if (valid) update(v);
      })
      .catch((e) => {
        if (valid) say(e);
      });
    return () => {
      valid = false;
    };
  }, [game.app, client]);
  const bind = (kind: Kind) =>
    run(async () => {
      const prev = links?.[kind];
      const saved = await rpc<Bindings>("gameClient", {
        game: game.app,
        client,
        kind,
        action: prev ? "unbind" : "bind",
      });
      update(saved);
      if (saved[kind] !== prev)
        tell(saved[kind] ? "已绑定游戏快捷方式" : "已解除绑定");
    });
  return (
    <div className="shortcutArea">
      <small>
        仅选择 {device.name} 为这款游戏生成的 .lnk
        快捷方式。未绑定时打开客户端，由你在里面操作。
      </small>
      <div className="flex wrap">
        {(["start", "stop"] as const).map((kind) => (
          <button key={kind} disabled={!links} onClick={() => bind(kind)}>
            {links?.[kind] ? "解除" : "绑定"}
            {kind === "start" ? "加速" : "停止"}快捷方式
          </button>
        ))}
      </div>
    </div>
  );
}

export function GameRow({
  game,
  clients,
}: {
  game: LibraryGame;
  clients: Accelerator[];
}) {
  const { state, confirm, upsert, edit, run, tell } = useApp();
  const rule = appRule(state.policy.rules, game.app);
  const [choice, setChoice] = useState<string | undefined>();
  const [expanded, setExpanded] = useState(false);
  const preferred = choice ?? rule?.accelerator ?? "";
  const { selected, live, automatic } = gameChoice(game, clients, preferred);
  const clientLabel = (device: Accelerator) =>
    clients.some((other) => other !== device && other.name === device.name)
      ? device.name + " · " + clientPath(device)
      : device.name;
  const attached = live.length === 1 ? live[0] : undefined;
  const multiple = live.length > 1;
  const isSelected =
    selected && attached && eq(clientPath(selected), clientPath(attached));
  const tag = rule?.gameMode;
  const labelLive = attached && clientLabel(attached);
  const editGame = () =>
    edit(
      rule && eq(rule.app, game.app)
        ? rule
        : gamePlan(game, state.policy.rules, "direct", preferred),
    );
  const status = multiple
    ? "检测到多个加速器连接"
    : attached && tag === "direct"
      ? "仍在转接 · 请停止 " + labelLive
      : attached
        ? preferred && !isSelected
          ? "实际转接 · " + labelLive
          : labelLive + " · 已确认转接"
        : tag === "accelerate"
          ? preferred && !selected
            ? "上次的加速器未找到"
            : "等待加速器接管"
          : tag === "direct"
            ? state.applied && !state.processOff
              ? "直连规则已加载"
              : "直连规则已保存"
            : rule
              ? "规则 · " + label(rule)
              : game.running
                ? "运行中"
                : "未设置";
  const open = async (device: Accelerator, kind: Kind | "open") => {
    if (!device.launcher) {
      tell(
        "已保存游戏设置，请在 " +
          device.name +
          " 中操作。未找到可打开的主程序。",
      );
      return;
    }
    try {
      const { sent } = await rpc<{ sent: boolean }>("gameClient", {
        action: "launch",
        kind,
        game: game.app,
        client: device.launcher,
      });
      if (kind === "open") tell("已请求打开 " + device.name);
      else if (sent)
        tell(
          "已向 " +
            device.name +
            " 发送" +
            (kind === "start" ? "加速" : "停止") +
            "请求，等待检测",
        );
      else
        tell(
          "请在 " +
            device.name +
            " 中" +
            (kind === "start" ? "开始" : "停止") +
            "加速「" +
            game.name +
            "」",
        );
    } catch (e) {
      tell(String(e));
    }
  };
  function choose(mode: Mode) {
    const accel = mode === "accelerate";
    if (accel && !selected) return;
    // Some drivers never expose a socket pair. Offer to stop only the
    // previous, explicitly selected client, never a newly detected one.
    const previous =
      tag === "accelerate" && rule?.accelerator
        ? clients.find((c) => c.running && eq(clientPath(c), rule.accelerator!))
        : undefined;
    const stop = attached ?? previous;
    const target = accel ? selected : stop;
    const requiresStop = accel ? !!attached && !isSelected : !!stop;
    const needsClient = !multiple && (accel ? !attached : !!stop);
    const planned = gamePlan(game, state.policy.rules, mode, preferred);
    const followUp = async (saved: State) => {
      const savedRule = appRule(saved.policy.rules, game.app);
      if (savedRule?.id !== planned.id || savedRule.gameMode !== mode) {
        tell("规则被更高优先级的应用规则覆盖，请检查规则顺序");
        return;
      }
      setChoice(undefined);
      if (multiple) {
        tell("多个客户端仍在转接，请先在客户端确认当前线路");
        return;
      }
      if (accel && attached && !isSelected) {
        tell("请先在 " + attached.name + " 停止加速，再点击所选的加速器");
        return;
      }
      if (needsClient && target) await open(target, accel ? "start" : "stop");
      else if (accel) tell("已识别 " + selected?.name + " 的游戏转接");
      else
        tell(
          tag === "accelerate" && !attached && clients.some((c) => c.running)
            ? "已保存直连规则。请确认已在加速器中停止本游戏"
            : saved.applied && !saved.processOff
              ? "游戏直连规则已加载，适用于新连接"
              : "已保存游戏直连设置，无需开启 Clash",
        );
    };
    const commit = () => {
      if (
        rule?.gameMode === mode &&
        (rule.accelerator || "") === planned.accelerator &&
        !!rule.gamePorts === planned.gamePorts &&
        eq(rule.app, planned.app)
      )
        return run(() => followUp(state));
      return upsert(planned, false, followUp);
    };
    const replace = rule && rule.action !== "direct";
    if (
      replace ||
      (game.running && rule?.gameMode !== mode) ||
      requiresStop ||
      multiple
    ) {
      confirm(
        accel ? "切换为游戏加速？" : "切换为游戏直连？",
        <>
          <p>
            {game.name} · {accel && selected ? clientLabel(selected) : "直连"}。
            {replace ? "将替换当前「" + label(rule) + "」应用规则。" : ""}
          </p>
          {accel && (
            <p>
              游戏交给加速器，Clash
              对游戏和可确认的加速端口使用直连，避免重复代理。
            </p>
          )}
          {requiresStop && (
            <p>
              {attached
                ? "当前由 " + labelLive + " 转接。"
                : "上次选择的 " + stop?.name + " 仍在运行。"}
              {accel
                ? "请先在原客户端停止加速，再启用新线路。"
                : "有停止快捷方式时将调用它，否则请在客户端停止。"}
              确认前仍显示原线路。
            </p>
          )}
          {multiple && <p>检测到多个加速器，不会自动开关客户端。</p>}
          <p>
            {state.online && state.linked
              ? "切换规则可能重载 Clash，建议在对局结束后操作。"
              : "设置保存在本机，加速器可以独立运行。"}
          </p>
        </>,
        accel ? "确认加速" : "确认直连",
        commit,
      );
    } else commit();
  }
  return (
    <section className="gameRow">
      <div className="gameRowMain">
        <button
          className="link libraryName"
          aria-label={game.name + " 设置"}
          aria-expanded={expanded}
          onClick={() => setExpanded(!expanded)}
        >
          {expanded ? <ChevronDown size={16} /> : <ChevronRight size={16} />}
          <span>
            <b>{game.name}</b>
            <small title={game.app}>
              {game.source} · {base(game.app)}
            </small>
          </span>
        </button>
        <span className="libraryStatus" title={status}>
          {status}
        </span>
        <select
          aria-label={game.name + " 加速器"}
          title={selected ? clientPath(selected) : "自动选择加速器"}
          value={preferred}
          onChange={(e) => setChoice(e.target.value)}
        >
          <option value="">
            {automatic
              ? "自动 · " + clientLabel(automatic)
              : clients.length
                ? "选择加速器"
                : "未检测到加速器"}
          </option>
          {preferred && !selected && (
            <option value={preferred}>不可用 · {base(preferred)}</option>
          )}
          {clients.map((d) => (
            <option key={clientPath(d)} value={clientPath(d)}>
              {clientLabel(d)}
              {!d.launcher ? " · 手动操作" : d.running ? " · 运行中" : ""}
            </option>
          ))}
        </select>
        <div className="segments">
          <button
            aria-label={game.name + "直连"}
            aria-pressed={tag === "direct"}
            onClick={() => choose("direct")}
          >
            直连
          </button>
          <button
            aria-label={game.name + "加速"}
            aria-pressed={
              tag === "accelerate" && (rule?.accelerator || "") === preferred
            }
            disabled={!selected}
            onClick={() => choose("accelerate")}
          >
            加速
          </button>
          <button
            title="编辑游戏规则"
            aria-label={game.name + " 编辑规则"}
            onClick={editGame}
          >
            <SlidersHorizontal size={15} />
          </button>
        </div>
      </div>
      {expanded && (
        <div className="gameRowOptions">
          <div className="flex wrap">
            <small className="cut" title={game.app}>
              {game.source} · {game.app}
            </small>
            <button className="link" onClick={editGame}>
              <SlidersHorizontal size={14} />
              编辑规则
            </button>
            {game.source === "手动添加" && (
              <button
                className="link"
                onClick={() =>
                  confirm(
                    "从游戏库移除？",
                    "只移除手动添加的记录。游戏文件和分流规则会保留，仍在运行或设置了游戏线路的项目仍可显示。",
                    "确认移除",
                    () =>
                      run(async () => {
                        await rpc("gameLibrary", {
                          action: "remove",
                          app: game.app,
                        });
                        tell("已移除手动记录");
                      }),
                  )
                }
              >
                移出游戏库
              </button>
            )}
            {selected?.launcher && (
              <button
                className="link"
                onClick={() => run(() => open(selected, "open"))}
              >
                <ExternalLink size={14} />
                打开{selected.name}
              </button>
            )}
          </div>
          {selected?.launcher && (
            <Shortcuts
              key={clientPath(selected)}
              game={game}
              device={selected}
            />
          )}
          {selected && !selected.launcher && (
            <small className="wrapPath">
              未确认 {clientPath(selected)}{" "}
              所属的启动器，请在该加速器中手动启停。
            </small>
          )}
        </div>
      )}
    </section>
  );
}
