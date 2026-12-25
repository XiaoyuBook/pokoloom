import type { EditorSession, IconStore, Tool } from "../core";
import type { IslandView } from "../render/IslandView";
import { Icon } from "./Icon";
import { ItemPicture } from "./ItemPicture";
import { useSession } from "./useSession";

const holding = (tool: Tool) => tool === "place" || tool === "area";

/** 快捷栏：从岛上切下来的一条地，格子嵌在土里，拿在手上的那格升起来。 */
export function Hotbar({
  session,
  icons,
  view,
}: {
  session: EditorSession;
  icons: IconStore | null;
  view: IslandView | null;
}) {
  const slots = useSession(session, (s) => s.slots);
  const catalog = useSession(session, (s) => s.plan.catalog);
  const held = useSession(session, (s) => (holding(s.tool) ? s.placeableId : null));
  return (
    <ol className="pl-hotbar" aria-label="快捷栏">
      {slots.map((id, i) => {
        const p = id === null ? undefined : catalog.placeables.get(id);
        return (
          <li key={i}>
            <button
              type="button"
              className="pl-slot"
              disabled={!p}
              aria-pressed={p !== undefined && p.id === held}
              aria-label={p ? `第 ${i + 1} 格，${p.name}` : `第 ${i + 1} 格，空`}
              title={p ? `${p.name}（${i + 1}）` : "从物件列表里选过的会放到这里"}
              onClick={() => p && session.choose(p.id)}
            >
              {p && <ItemPicture placeable={p} icons={icons} view={view} />}
              <kbd>{i + 1}</kbd>
            </button>
          </li>
        );
      })}
    </ol>
  );
}

/** 快捷栏上方的一行：手上拿着什么、选中了什么，或当前工具怎么用。 */
export function Hand({ session }: { session: EditorSession }) {
  const tool = useSession(session, (s) => s.tool);
  const selected = useSession(session, (s) => s.selection.size);
  if (selected > 0) return <Selection session={session} />;
  if (holding(tool)) return <Held session={session} />;
  return (
    <p className="pl-hand">
      {tool === "select"
        ? "点物件选中，拖动搬走。按住 Shift 拖动可以框选一片"
        : "点物件，或按住拖过去，从规划里擦掉"}
    </p>
  );
}

function Held({ session }: { session: EditorSession }) {
  const id = useSession(session, (s) => s.placeableId);
  const catalog = useSession(session, (s) => s.plan.catalog);
  const tool = useSession(session, (s) => s.tool);
  const rotation = useSession(session, (s) => s.rotation);
  const repeat = useSession(session, (s) => s.repeat);
  const fresh = useSession(session, (s) => s.plan.pieces.size === 0 && !s.corner);
  const p = id === null ? undefined : catalog.placeables.get(id);
  if (!p) return <p className="pl-hand">先从物件列表里选一样</p>;
  const { x, y, z } = p.size;
  return (
    <div className="pl-hand">
      <strong>{p.name}</strong>
      <span className="pl-num" title="宽 × 高 × 深">
        {x}×{y}×{z}
      </span>
      <button
        type="button"
        className="pl-hand-button pl-num"
        title="顺时针旋转 90°（R）"
        onClick={() => session.rotate()}
      >
        <Icon name="rotate" />
        {rotation}°
      </button>
      {tool === "area" && (
        <span className="pl-stepper" role="group" aria-label="叠放层数">
          叠
          <button
            type="button"
            aria-label="少叠一层"
            disabled={repeat === 1}
            onClick={() => session.setRepeat(repeat - 1)}
          >
            −
          </button>
          <output className="pl-num">{repeat}</output>
          <button
            type="button"
            aria-label="多叠一层"
            onClick={() => session.setRepeat(repeat + 1)}
          >
            +
          </button>
          层
        </span>
      )}
      {fresh && (
        <span className="pl-hand-tip">
          {tool === "area" ? "在地面拖出一片，松手铺满" : "点地面放下，按住拖动连着放"}
        </span>
      )}
    </div>
  );
}

function Selection({ session }: { session: EditorSession }) {
  const selection = useSession(session, (s) => s.selection);
  const plan = useSession(session, (s) => s.plan);
  const site = useSession(session, (s) => s.site);
  useSession(session, (s) => s.revision);
  const only = selection.size === 1 ? plan.pieces.get([...selection][0]!) : undefined;
  const placeable = only && plan.catalog.placeables.get(only.placeableId);
  const box = only && plan.boxOf(only);
  return (
    <section className="pl-hand pl-selection" aria-label="已选物件">
      <strong>{placeable?.name ?? `已选 ${selection.size.toLocaleString("en")} 个物件`}</strong>
      {only && box && (
        <dl className="pl-num">
          <div>
            <dt>位置</dt>
            <dd>
              {only.at.x}, {only.at.y}, {only.at.z}
            </dd>
          </div>
          <div>
            <dt>占地</dt>
            <dd>
              宽 {box.size.x} 高 {box.size.y} 深 {box.size.z}
            </dd>
          </div>
          <div>
            <dt>朝向</dt>
            <dd>{only.rotation}°</dd>
          </div>
          <div>
            <dt>状态</dt>
            <dd>{site?.confirmed(box) ? "现场已确认占用" : site ? "计划，现场未确认" : "计划"}</dd>
          </div>
        </dl>
      )}
      <span className="pl-hand-actions">
        <button
          type="button"
          className="pl-hand-button"
          title="顺时针旋转 90°（R）"
          onClick={() => session.rotate()}
        >
          <Icon name="rotate" />
          旋转
        </button>
        <button
          type="button"
          className="pl-hand-button"
          title="从规划中删除（Delete）。只改规划，不会拆除现场的建筑"
          onClick={() => session.removeSelected()}
        >
          <Icon name="remove" />
          从规划中删除
        </button>
      </span>
    </section>
  );
}

/** 上一次操作的结果，或失败的原因。 */
export function Message({ session }: { session: EditorSession }) {
  const notice = useSession(session, (s) => s.notice);
  return (
    <div className="pl-message-area" role="status">
      {notice && (
        <p className="pl-message" data-tone={notice.tone}>
          <span>{notice.text}</span>
          <button type="button" aria-label="关闭提示" onClick={() => session.dismissNotice()}>
            <Icon name="close" />
          </button>
        </p>
      )}
    </div>
  );
}
