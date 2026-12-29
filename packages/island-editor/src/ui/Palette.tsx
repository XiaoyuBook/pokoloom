import { type KeyboardEvent, useEffect, useMemo, useRef, useState } from "react";
import { ROTATIONS, type EditorSession, type IconStore, type Limits, type Placeable } from "../core";
import { footprintThumbnail, useVisibleRows } from "../icons";
import type { IslandView } from "../render/IslandView";
import { Icon } from "../paper";
import { ItemPicture } from "./ItemPicture";
import { useSession } from "./useSession";

export { footprintThumbnail };

const ROW = 44;

export function fitsLimits(p: Placeable, limits: Limits): boolean {
  const rotations = p.allowedRotations ?? ROTATIONS;
  return rotations.some((rotation) => {
    const size = p.boundsByRotation[rotation];
    if (size.x > limits.side || size.z > limits.side || size.y > limits.height) return false;
    return size.x * size.y * size.z <= limits.cells;
  });
}

interface Props {
  session: EditorSession;
  icons: IconStore | null;
  view: IslandView | null;
  onChoose: () => void;
}

export function Palette({ session, icons, view, onChoose }: Props) {
  const catalog = useSession(session, (s) => s.plan.catalog);
  const limits = useSession(session, (s) => s.plan.limits);
  const chosen = useSession(session, (s) => (s.tool === "select" ? null : s.placeableId));
  const [query, setQuery] = useState("");
  const [wanted, setCategory] = useState("");
  const [cursor, setCursor] = useState(0);
  const list = useRef<HTMLUListElement>(null);
  /** 方向键移动后，等目标行渲染出来再聚焦。 */
  const focusCursor = useRef(false);

  const groups = useMemo(
    () => Map.groupBy(catalog.placeables.values(), (p) => p.category),
    [catalog],
  );
  // 换目录后，原来的分类可能已经不存在。
  const category = groups.has(wanted) ? wanted : "";
  const found = useMemo(() => {
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    const items = category ? groups.get(category)! : [...groups.values()].flat();
    return items.filter((p) => {
      const text = `${p.name} ${p.id} ${p.category}`.toLowerCase();
      return words.every((word) => text.includes(word));
    });
  }, [groups, category, query]);

  const rows = useVisibleRows(found.length, ROW);
  const active = Math.min(cursor, Math.max(0, found.length - 1));
  const shown = [];
  // 键盘停在的那一行始终保留，滚走后焦点和 Tab 顺序不会丢。
  if (active < rows.first) shown.push(active);
  for (let i = rows.first; i < rows.end; i++) shown.push(i);
  if (active >= rows.end && found.length > 0) shown.push(active);

  const restart = () => {
    setCursor(0);
    rows.reveal(0);
  };
  useEffect(() => {
    if (!focusCursor.current) return;
    focusCursor.current = false;
    list.current?.querySelector<HTMLElement>(`[data-row="${active}"]`)?.focus({
      preventScroll: true,
    });
  });
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.ctrlKey || e.metaKey || e.altKey || found.length === 0) return;
    const step = { ArrowDown: 1, ArrowUp: -1, Home: -Infinity, End: Infinity }[e.key];
    if (step === undefined) return;
    // Home 和方向键在画面里另有用途。
    e.preventDefault();
    e.stopPropagation();
    const next = Math.min(found.length - 1, Math.max(0, active + step));
    focusCursor.current = true;
    setCursor(next);
    rows.reveal(next);
  };

  return (
    <div className="pl-palette">
      <div className="pl-fold pl-palette-find">
        <label className="pl-palette-search">
          <Icon name="find" />
          <input
            type="search"
            className="pl-input"
            placeholder="名称、编号或分类"
            aria-label="查找物件"
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              restart();
            }}
          />
        </label>
        <div className="pl-select">
          <select
            aria-label="分类"
            value={category}
            onChange={(e) => {
              setCategory(e.target.value);
              restart();
            }}
          >
            <option value="">全部分类（{catalog.placeables.size}）</option>
            {[...groups].map(([name, items]) => (
              <option key={name} value={name}>
                {name}（{items.length}）
              </option>
            ))}
          </select>
          <p className="pl-muted" role="status">
            {found.length > 0
              ? `${found.length.toLocaleString("en")} 种物件`
              : "没有找到，换个词试试"}
          </p>
          <Icon name="down" />
        </div>
      </div>
      <div className="pl-palette-list" ref={rows.ref} onKeyDown={onKeyDown}>
        <ul ref={list} aria-label="物件" style={{ height: found.length * ROW }}>
          {shown.map((i) => {
            const p = found[i]!;
            const blocked = !fitsLimits(p, limits);
            return (
              <li
                key={p.id}
                aria-setsize={found.length}
                aria-posinset={i + 1}
                style={{ top: i * ROW, height: ROW }}
              >
                <button
                  type="button"
                  className="pl-item"
                  data-row={i}
                  tabIndex={i === active ? 0 : -1}
                  aria-pressed={p.id === chosen}
                  disabled={blocked}
                  data-unplaceable={blocked ? "true" : undefined}
                  title={blocked ? "物件尺寸超过编辑器上限，不能放置" : p.name}
                  onFocus={() => setCursor(i)}
                  onClick={() => {
                    if (blocked) return;
                    session.choose(p.id);
                    onChoose();
                  }}
                >
                  <ItemPicture placeable={p} icons={icons} view={view} />
                  <span className="pl-item-text">
                    <span className="pl-item-name">{p.name}</span>
                    <span className="pl-item-info pl-num">
                      <span>
                        {blocked ? "超过编辑器上限，不能放置" : `${p.id} ${p.category}`}
                      </span>
                      <span title="宽 × 高 × 深">
                        {p.size.x}×{p.size.y}×{p.size.z}
                      </span>
                    </span>
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      </div>
    </div>
  );
}
