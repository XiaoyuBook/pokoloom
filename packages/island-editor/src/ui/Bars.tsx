import { type EditorSession, SURVEY, type Terrain, type Tool, placeNear } from "../core";
import { Icon, type IconName } from "./Icon";
import { useSession } from "./useSession";

/** 左上角：现在在哪里，怎么回去。 */
export function Whereabouts({ session, onLeave }: { session: EditorSession; onLeave: () => void }) {
  const plan = useSession(session, (s) => s.plan);
  const plot = useSession(session, (s) => s.plot);
  const { name } = plan.terrain;
  if (!plot) {
    return (
      <div className="pl-where">
        <h2>{name ?? "整份规划"}</h2>
        <p>
          {plan.terrain.survey
            ? plan.terrain.survey.includes(SURVEY.preset)
              ? "带圆点的是初始地形，没有核实过你岛上是不是还这样；带条纹的是未知"
              : "地形来自扫描，只代表扫的那一刻；带条纹的是未知，带叉的是矛盾"
            : name
              ? "地形是示意的，不是你岛上的实际地形"
              : "地面是空白的，不代表实际地形"}
        </p>
      </div>
    );
  }
  const place = placeNear(plan, plot);
  return (
    <div className="pl-where" data-inside>
      {session.hasOverview && (
        <button type="button" className="pl-back" title="回到全岛（Esc）" onClick={onLeave}>
          <Icon name="back" />
          全岛
        </button>
      )}
      <h2>{place ? place.name : (name ?? "空白平台")}</h2>
    </div>
  );
}

const SOURCES: Record<number, string> = {
  [SURVEY.clear]: "本人扫描",
  [SURVEY.edited]: "本人改过",
  [SURVEY.preset]: "默认，没有核实过",
  [SURVEY.unknown]: "未知",
  [SURVEY.conflict]: "本人扫描，前后矛盾",
  [SURVEY.outside]: "默认，不属于岛",
};
/** 这一列的数据从哪来。没有勘测数据的地形返回 null。 */
export function sourceText(terrain: Terrain, x: number, z: number): string | null {
  if (!terrain.survey || !terrain.inside(x, z)) return null;
  const changed = terrain.changes.some((c) => c.x === x && c.z === z);
  return `来源：${SOURCES[terrain.surveyAt(x, z)]}${changed ? "，与默认不同" : ""}`;
}

const TOOLS: [Tool, IconName, string, string, string][] = [
  ["place", "place", "放置", "B", "点一下放一个，按住拖动连着放"],
  ["area", "area", "铺一片", "G", "拖出一块区域，整片铺满"],
  ["select", "select", "选择", "V", "选中后可以搬动、旋转、删除"],
  ["erase", "erase", "擦除", "X", "从规划里擦掉，不会拆除现场的建筑"],
];

export function ToolRail({
  session,
  itemsOpen,
  onItems,
}: {
  session: EditorSession;
  itemsOpen: boolean;
  onItems: () => void;
}) {
  const tool = useSession(session, (s) => s.tool);
  return (
    <div className="pl-rail" role="toolbar" aria-label="工具" aria-orientation="vertical">
      <button
        type="button"
        className="pl-tool"
        aria-expanded={itemsOpen}
        title={itemsOpen ? "收起物件列表" : "打开物件列表"}
        onClick={onItems}
      >
        <Icon name="list" />
        <span>物件</span>
      </button>
      <hr />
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
          <span>{label}</span>
        </button>
      ))}
    </div>
  );
}

export function History({ session }: { session: EditorSession }) {
  useSession(session, (s) => s.revision);
  useSession(session, (s) => s.plan);
  return (
    <div className="pl-group" role="group" aria-label="历史">
      <button
        type="button"
        className="pl-button"
        aria-label="撤销"
        title="撤销（Ctrl+Z）"
        disabled={!session.canUndo}
        onClick={() => session.undo()}
      >
        <Icon name="undo" />
      </button>
      <button
        type="button"
        className="pl-button"
        aria-label="重做"
        title="重做（Ctrl+Shift+Z）"
        disabled={!session.canRedo}
        onClick={() => session.redo()}
      >
        <Icon name="redo" />
      </button>
    </div>
  );
}

export function StatusBar({ session }: { session: EditorSession }) {
  const plan = useSession(session, (s) => s.plan);
  const plot = useSession(session, (s) => s.plot);
  const cursor = useSession(session, (s) => s.cursor);
  const preview = useSession(session, (s) => s.preview);
  const dirty = useSession(session, (s) => s.dirty);
  const hasSite = useSession(session, (s) => s.site !== null);
  useSession(session, (s) => s.revision);
  const { min, size } = plan.bounds;
  const source = plot && cursor && sourceText(plan.terrain, cursor.x - min.x, cursor.z - min.z);
  return (
    <footer className="pl-status pl-num">
      {plot && (
        <span className="pl-status-cursor">
          {cursor ? `x ${cursor.x}  y ${cursor.y}  z ${cursor.z}` : "指向地面查看坐标"}
        </span>
      )}
      {source && <span>{source}</span>}
      {preview && (preview.kind === "area" || preview.kind === "pick") && (
        <span>
          范围 {preview.box.size.x}×{preview.box.size.y}×{preview.box.size.z}
        </span>
      )}
      {hasSite ? (
        <span className="pl-legend">
          <i className="pl-key pl-key-plan" />
          计划
          <i className="pl-key pl-key-confirmed" />
          现场已确认占用
          <i className="pl-key pl-key-unknown" />
          未知
        </span>
      ) : (
        <span>画面里的都是计划，未接入现场核对</span>
      )}
      <span className="pl-status-end">
        {plan.pieces.size.toLocaleString("en")} 个物件，范围 {size.x}×{size.y}×{size.z}
        {dirty && "，未保存"}
      </span>
    </footer>
  );
}
