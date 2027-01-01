import { type EditorSession, type Vec3, vec } from "../core";
import type { Drive, IslandView } from "../render/IslandView";

const DRIVES: Readonly<Record<string, Drive>> = {
  w: "forward",
  s: "back",
  a: "left",
  d: "right",
  q: "turnLeft",
  e: "turnRight",
};
const ARROWS: Readonly<Record<string, Drive>> = {
  arrowup: "forward",
  arrowdown: "back",
  arrowleft: "left",
  arrowright: "right",
};
const TOOLS = { v: "select", b: "place", g: "area", x: "erase" } as const;

/** 浏览器和 React 的键盘事件都行。 */
type KeyPress = Pick<KeyboardEvent, "key" | "repeat" | "ctrlKey" | "metaKey" | "altKey" | "shiftKey"> & {
  readonly target: EventTarget | null;
  preventDefault(): void;
};

const back = (v: Vec3) => vec(0 - v.x, 0, 0 - v.z);
const typing = (e: KeyPress) =>
  (e.target as HTMLElement).closest("input, textarea, select") !== null;

/** 编辑器的快捷键。`inView` 表示焦点在三维画面上，方向键和回车只在这时有用。 */
export function onKeyDown(
  e: KeyPress,
  session: EditorSession,
  view: IslandView | null,
  inView: boolean,
): void {
  if (typing(e)) return;
  if (act(e, session, view, inView) !== false) e.preventDefault();
}

/** 松开按住移动镜头的键。焦点中途移到别处也要停下来。 */
export function onKeyUp(e: KeyPress, view: IslandView | null): void {
  const key = e.key.toLowerCase();
  const drive = DRIVES[key] ?? ARROWS[key];
  if (drive) view?.drive(drive, false);
}

/** 返回 false 表示这个键没有用处，交还给浏览器。 */
function act(
  e: KeyPress,
  session: EditorSession,
  view: IslandView | null,
  inView: boolean,
): unknown {
  const key = e.key.toLowerCase();
  if (e.ctrlKey || e.metaKey) {
    if (key === "z") return e.shiftKey ? session.redo() : session.undo();
    if (key === "y") return session.redo();
    if (key === "a" && session.state.plot && !session.state.building) return session.selectVisible();
    return false;
  }
  if (e.altKey) return false;

  // 以下的键俯瞰时也有用。
  switch (key) {
    case "escape":
      // 按一下退一步。外层可能把按住 Esc 用作急停，那时不能一路退出地块。
      return e.repeat || session.cancel();
    case "t":
      return view?.topView();
    case "home":
      return view?.resetCamera();
    case "+":
    case "=":
      return view?.zoom(0.85);
    case "-":
      return view?.zoom(1.18);
  }
  if (DRIVES[key]) return view?.drive(DRIVES[key], true);

  const { plot, layer, slots, selection } = session.state;
  if (!plot) {
    const drive = inView && ARROWS[key];
    return drive ? view?.drive(drive, true) : false;
  }
  if (session.state.building) {
    // 整栋落位时只挪那栋建筑：单块的工具、快捷栏、旋转、吸取、删除和换层都不响应，免得动到规划。
    if (key === "h") return view?.focus();
    if (!inView) return false;
    // 确认不了也算用掉了这个键。
    if (key === "enter" || key === " ") return void session.confirmBuilding();
    if (!view) return false;
    const { right, down } = view.screenAxes();
    const step = { arrowright: right, arrowleft: back(right), arrowdown: down, arrowup: back(down) }[key];
    return step ? session.nudge(step) : false;
  }
  if (Object.hasOwn(TOOLS, key)) return session.setTool(TOOLS[key as keyof typeof TOOLS]);
  if (/^[1-9]$/.test(key)) {
    const id = slots[Number(key) - 1];
    return id ? session.choose(id) : false;
  }
  switch (key) {
    case "r":
      return session.rotate(e.shiftKey ? -1 : 1);
    // 不用 F：宿主拿它在岛和游戏画面之间互换，编辑器先接了，建造时就换不过去。
    case "h":
      return view?.focus();
    case "c":
      return session.pick();
    case "delete":
    case "backspace":
      return session.removeSelected();
    // 没有独立翻页键的键盘用方括号。
    case "]":
    case "[":
    case "pageup":
    case "pagedown": {
      const step = key === "pageup" || key === "]" ? 1 : -1;
      if (e.shiftKey && selection.size > 0) return session.nudge(vec(0, step, 0));
      return session.setLayer(layer + step);
    }
  }
  if (!inView) return false;
  if (key === "enter" || key === " ") return confirmAtCursor(session);
  if (!view) return false;
  const { right, down } = view.screenAxes();
  switch (key) {
    case "arrowright":
      return session.nudge(right);
    case "arrowleft":
      return session.nudge(back(right));
    case "arrowdown":
      return session.nudge(down);
    case "arrowup":
      return session.nudge(back(down));
  }
  return false;
}

/** 键盘确认：区域工具第一次定起点，第二次落下；选择工具选中光标处的物件。 */
function confirmAtCursor(session: EditorSession): void {
  const { tool, cursor, corner, plan } = session.state;
  if (!cursor) return;
  if (tool === "select" && !corner) {
    const piece = plan.pieceAt(cursor);
    session.select(piece ? [piece.id] : []);
  } else if (tool === "area" && !corner) {
    session.startArea(cursor);
  } else {
    session.apply();
  }
}
