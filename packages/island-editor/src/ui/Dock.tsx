import type { CSSProperties } from "react";
import type { EditorSession, IconStore, Tool } from "../core";
import { Icon, Numeral } from "../paper";
import type { IslandView } from "../render/IslandView";
import { ItemPicture } from "./ItemPicture";
import { useSession } from "./useSession";

const holding = (tool: Tool) => tool === "place" || tool === "area";

/** 快捷栏：九枚连着的邮票，拿在手上的那枚撕起来一点。 */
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
        const chosen = p !== undefined && p.id === held;
        return (
          <li key={i}>
            <button
              type="button"
              className="pl-stamp pl-slot"
              disabled={!p}
              aria-pressed={chosen}
              aria-label={p ? `第 ${i + 1} 格，${p.name}` : `第 ${i + 1} 格，空`}
              title={p ? `${p.name}（${i + 1}）` : "从物件列表里选过的会放到这里"}
              onClick={() => p && session.choose(p.id)}
            >
              <span className="pl-face" data-tone={chosen ? "yellow" : undefined}>
                {p && <ItemPicture placeable={p} icons={icons} view={view} />}
                <Numeral size={12} weight={20}>
                  {i + 1}
                </Numeral>
              </span>
            </button>
          </li>
        );
      })}
    </ol>
  );
}

/** 快捷栏上方的一枚：手上拿着什么、选中了什么，或当前工具怎么用。什么都放不了时没有它。 */
export function Hand({ session }: { session: EditorSession }) {
  const tool = useSession(session, (s) => s.tool);
  const selected = useSession(session, (s) => s.selection.size);
  // 拿着的东西在第几格，这一枚就停在那一格上面。
  const slot = useSession(session, (s) => (holding(s.tool) ? s.slots.indexOf(s.placeableId) : -1));
  const canBuild = useSession(session, () => session.canBuild);
  const picking = useSession(session, (s) => (s.preview?.kind === "pick" ? s.preview.box.size : null));
  const kind = picking ? "pick" : selected > 0 ? "selection" : holding(tool) ? "held" : "tip";
  if (!canBuild) return null;
  return (
    <div
      className="pl-stamp pl-hand"
      style={{ "--pl-slot": kind === "held" && slot >= 0 ? slot : 3 } as CSSProperties}
    >
      {picking ? (
        <p className="pl-face" data-tone="yellow">
          <span className="pl-hand-area">
            框选 <Size title="正在拉出的范围">{picking}</Size>
          </span>
        </p>
      ) : kind === "selection" ? (
        <Selection session={session} />
      ) : kind === "held" ? (
        <Held session={session} />
      ) : (
        <p className="pl-face">
          {tool === "select"
            ? "点物件选中，拖动搬走。按住 Shift 拖动可以框选一片"
            : "点物件，或按住拖过去，从规划里擦掉"}
        </p>
      )}
    </div>
  );
}

function Held({ session }: { session: EditorSession }) {
  const id = useSession(session, (s) => s.placeableId);
  const catalog = useSession(session, (s) => s.plan.catalog);
  const tool = useSession(session, (s) => s.tool);
  const rotation = useSession(session, (s) => s.rotation);
  const repeat = useSession(session, (s) => s.repeat);
  const preview = useSession(session, (s) => s.preview);
  const fresh = useSession(session, (s) => s.plan.pieces.size === 0 && !s.corner);
  const p = id === null ? undefined : catalog.placeables.get(id);
  if (!p) return <p className="pl-face">先从物件列表里选一样</p>;
  return (
    <div className="pl-face" data-tone="yellow">
      <strong>{p.name}</strong>
      <Size title="宽 × 高 × 深">{p.size}</Size>
      <button
        type="button"
        className="pl-hand-button"
        title="顺时针旋转 90°（R）"
        onClick={() => session.rotate()}
      >
        <Icon name="rotate" />
        <Numeral size={12}>{`${rotation}°`}</Numeral>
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
          <output>
            <Numeral size={13}>{repeat}</Numeral>
          </output>
          <button type="button" aria-label="多叠一层" onClick={() => session.setRepeat(repeat + 1)}>
            +
          </button>
          层
        </span>
      )}
      {preview?.kind === "area" && (
        <span className="pl-hand-area">
          铺满 <Size title="正在拉出的范围">{preview.box.size}</Size>
        </span>
      )}
      {fresh && preview?.kind !== "area" && (
        <span>
          {tool === "area" ? "在地面拖出一片，松手铺满" : "点地面放下，按住拖动连着放"}
        </span>
      )}
    </div>
  );
}

function Size({ title, children: { x, y, z } }: {
  title: string;
  children: { readonly x: number; readonly y: number; readonly z: number };
}) {
  return (
    <span title={title}>
      <Numeral size={12}>{`${x}×${y}×${z}`}</Numeral>
    </span>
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
    <section className="pl-face pl-selection" data-tone="yellow" aria-label="已选物件">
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

/** 撤销和重做。俯瞰时没有可撤销的就不出现。 */
export function History({ session, always }: { session: EditorSession; always: boolean }) {
  useSession(session, (s) => s.revision);
  useSession(session, (s) => s.plan);
  if (!always && !session.canUndo && !session.canRedo) return null;
  return (
    <div className="pl-stamp pl-flat pl-history" role="group" aria-label="历史">
      <div className="pl-face">
        <button
          type="button"
          aria-label="撤销"
          title="撤销（Ctrl+Z）"
          disabled={!session.canUndo}
          onClick={() => session.undo()}
        >
          <Icon name="undo" />
        </button>
        <button
          type="button"
          aria-label="重做"
          title="重做（Ctrl+Shift+Z）"
          disabled={!session.canRedo}
          onClick={() => session.redo()}
        >
          <Icon name="redo" />
        </button>
      </div>
    </div>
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
