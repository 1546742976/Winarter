import { ChevronDown, ChevronRight, Layers } from "lucide-react";
import { useApp } from "./store";
import {
  fresh,
  label,
  ruleDirection,
  trafficLabel,
  type Connection,
} from "./types";
import { missingPaths, parentRule, type Bucket, type Row } from "./catalog";

function summary(group: Bucket) {
  const flows = new Map<string, Connection>();
  const counts = { direct: 0, proxy: 0, unset: 0, other: 0 };
  for (const item of group.members) {
    counts[ruleDirection(item.inherited || item.r)]++;
    for (const c of item.list) flows.set(c.id, c);
  }
  const texts = [];
  if (counts.direct) texts.push("直连 " + counts.direct);
  if (counts.proxy) texts.push("代理 " + counts.proxy);
  if (counts.unset) texts.push("未设置 " + counts.unset);
  if (counts.other) texts.push("其他 " + counts.other);
  return {
    text: texts.join(" · "),
    actual: trafficLabel([...flows.values()]),
    mixed: texts.length > 1,
  };
}
export function Identity({
  title,
  subtitle,
}: {
  title: string;
  subtitle?: string;
}) {
  return (
    <span className="identity">
      <b>{title}</b>
      {subtitle && subtitle !== title && <small>{subtitle}</small>}
    </span>
  );
}

export function GroupLine({
  group,
  active,
  open,
  toggle,
}: {
  group: Bucket;
  active: boolean;
  open: boolean;
  toggle: () => void;
}) {
  const { text, actual, mixed } = summary(group);
  const hint =
    group.root ||
    (group.date && (group.estimated ? "估算 · " : "") + group.date);
  return (
    <button
      className={"gridRow item groupLine" + (active ? " selected" : "")}
      aria-expanded={open}
      aria-label={(open ? "收起 " : "展开 ") + group.name}
      onClick={toggle}
    >
      <div className="flex name" title={group.root || group.name}>
        <Layers size={16} />
        <Identity title={group.name} subtitle={hint} />
      </div>
      <span>{group.members.length} 项</span>
      <span className="groupPolicy" title={text}>
        {mixed ? "多种规则" : text}
      </span>
      <span title={actual}>{actual}</span>
      {open ? <ChevronDown size={15} /> : <ChevronRight size={15} />}
    </button>
  );
}

export function GroupDetail({
  group,
  pick,
}: {
  group: Bucket;
  pick: (item: Row) => void;
}) {
  const { state, save, upsert, confirm } = useApp();
  const { name, members, root } = group;
  const main = root ? parentRule(state.policy.rules, root) : undefined;
  const paths = missingPaths(members);
  function apply(action: "direct" | "proxy") {
    const verb = action === "direct" ? "直连" : "代理";
    if (root) {
      confirm(
        "设置整个网站？",
        "将 " +
          root +
          " 和它的子域名设为" +
          verb +
          "。保留已有子域名例外、精确匹配和限定应用的规则。此操作也会覆盖当前列表外尚未单独设置的子域名。",
        "确认" + verb,
        () =>
          upsert({
            ...(main || fresh(root)),
            action,
            target: "",
            disabled: false,
          }),
      );
    } else if (paths.length) {
      confirm(
        "为 " + paths.length + " 个程序补充规则？",
        <>
          <p>
            只为本组当前筛选出的未设置程序添加{verb}规则，保留所有已有规则。
          </p>
          <div className="groupPreview">
            {paths.map((p) => (
              <p key={p}>{p}</p>
            ))}
          </div>
        </>,
        "确认" + verb,
        () =>
          save({
            ...state.policy,
            rules: [
              ...state.policy.rules,
              ...paths.map((path) => ({ ...fresh("", path), action })),
            ],
          }),
      );
    }
  }
  return (
    <aside className="panel detail groupDetail">
      <h2>{name}</h2>
      <p className="path">
        {root || "同一应用的程序与服务"} · {members.length} 项
      </p>
      <p className="groupCounts">{summary(group).text}</p>
      <hr />
      <p>
        {root
          ? "主域名及子域名"
          : "批量补全 · " + paths.length + " 个未设置程序"}
      </p>
      {(root || paths.length > 0) && (
        <div className="segments">
          {(["proxy", "direct"] as const).map((action) => (
            <button
              key={action}
              aria-pressed={!!main && !main.disabled && main.action === action}
              onClick={() => apply(action)}
            >
              {root ? "整站" : "补全"}
              {action === "proxy" ? "代理" : "直连"}
            </button>
          ))}
        </div>
      )}
      <p className="muted">
        {root
          ? "子域名例外继续保留，可在下方单独调整。"
          : "保留已有规则。选择一项可单独设置。"}
      </p>
      <hr />
      {members.map((item) => (
        <button
          key={item.key}
          className="member link"
          title={item.domain || item.app}
          onClick={() => pick(item)}
        >
          <Identity
            title={item.domain || item.name}
            subtitle={item.domain ? item.status : item.app}
          />
          <span className="cut">
            {item.inherited ? "继承 · " : ""}
            {label(item.inherited || item.r)}
          </span>
          <ChevronRight size={14} />
        </button>
      ))}
    </aside>
  );
}
