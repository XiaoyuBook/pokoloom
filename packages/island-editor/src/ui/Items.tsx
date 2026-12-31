import type { ReactNode } from "react";
import type { EditorSession, Tool } from "../core";
import { Icon, type IconName } from "../paper";
import { useSession } from "./useSession";

const TOOLS: [Tool, IconName, string, string, string][] = [
  ["place", "place", "放置", "B", "点一下放一个，按住拖动连着放"],
  ["area", "area", "铺一片", "G", "拖出一块区域，整片铺满"],
  ["select", "select", "选择", "V", "选中后可以搬动、旋转、删除"],
  ["erase", "erase", "擦除", "X", "从规划里擦掉，不会拆除现场的建筑"],
];

/** 左边的一张信纸：封面上是四种工具，下面是物件。收起后只留封面。 */
export function Items({
  session,
  open,
  edge,
  onToggle,
  children,
}: {
  session: EditorSession;
  open: boolean;
  /** 封面从哪边遮住画面，取景时让开。列表打开时盖在画面上，不算。 */
  edge: "left" | "top" | undefined;
  onToggle: () => void;
  children: ReactNode;
}) {
  const tool = useSession(session, (s) => s.tool);
  return (
    <div className="pl-letter pl-items" data-open={open || undefined}>
      <div className="pl-fold pl-tools" data-tone="blue" data-edge={edge} role="toolbar" aria-label="工具">
        {TOOLS.map(([value, icon, label, key, title]) => (
          <button
            key={value}
            type="button"
            className="pl-tool"
            aria-pressed={tool === value}
            title={`${title}（${key}）`}
            onClick={() => session.setTool(value)}
          >
            <Icon name={icon} />
            {label}
          </button>
        ))}
        <button
          type="button"
          className="pl-tools-fold"
          aria-expanded={open}
          aria-label="物件列表"
          title={open ? "收起物件列表" : "打开物件列表"}
          onClick={onToggle}
        >
          <Icon name={open ? "up" : "down"} />
        </button>
      </div>
      {open && children}
    </div>
  );
}
