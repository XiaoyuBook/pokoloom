import { useMemo, useState } from "react";
import { ROTATIONS, type EditorSession, type Limits, type Placeable } from "../core";
import { useSession } from "./useSession";

const THUMBNAIL_SIZE = 22;

export function fitsLimits(p: Placeable, limits: Limits): boolean {
  const rotations = p.allowedRotations ?? ROTATIONS;
  return rotations.some((rotation) => {
    const size = p.boundsByRotation[rotation];
    if (size.x > limits.side || size.z > limits.side || size.y > limits.height) return false;
    return size.x * size.y * size.z <= limits.cells;
  });
}

export function footprintThumbnail(size: Pick<Placeable["size"], "x" | "z">): {
  x: number;
  y: number;
  width: number;
  depth: number;
  grid: string;
} {
  const unit = THUMBNAIL_SIZE / Math.max(size.x, size.z, 2);
  const width = Math.max(2, Math.min(THUMBNAIL_SIZE, size.x * unit));
  const depth = Math.max(2, Math.min(THUMBNAIL_SIZE, size.z * unit));
  const x = (28 - width) / 2;
  const y = (28 - depth) / 2;
  const grid =
    unit >= 2
      ? [
          ...Array.from({ length: size.x - 1 }, (_, i) => `M${x + (i + 1) * unit} ${y}v${depth}`),
          ...Array.from({ length: size.z - 1 }, (_, i) => `M${x} ${y + (i + 1) * unit}h${width}`),
        ].join("")
      : "";
  return { x, y, width, depth, grid };
}

/** 俯视占地的缩略图，比例取自目录尺寸，粗边表示正面。 */
function Footprint({ placeable: { size } }: { placeable: Placeable }) {
  const { x, y, width: w, depth: d, grid: inner } = footprintThumbnail(size);
  return (
    <svg className="pl-footprint" viewBox="0 0 28 28" aria-hidden="true">
      <path className="pl-footprint-grid" d={inner} />
      <rect x={x} y={y} width={w} height={d} />
      <path className="pl-footprint-front" d={`M${x} ${y + d}h${w}`} />
    </svg>
  );
}

export function Palette({ session, onChoose }: { session: EditorSession; onChoose: () => void }) {
  const catalog = useSession(session, (s) => s.plan.catalog);
  const limits = useSession(session, (s) => s.plan.limits);
  const chosen = useSession(session, (s) => (s.tool === "select" ? null : s.placeableId));
  const [query, setQuery] = useState("");
  const groups = useMemo(() => {
    const text = query.trim().toLowerCase();
    const found = [...catalog.placeables.values()].filter(
      (p) => !text || p.name.toLowerCase().includes(text) || p.id.includes(text),
    );
    return [...Map.groupBy(found, (p) => p.category)];
  }, [catalog, query]);

  return (
    <div className="pl-palette">
      <input
        type="search"
        className="pl-input"
        placeholder="查找物件"
        aria-label="查找物件"
        value={query}
        onChange={(e) => setQuery(e.target.value)}
      />
      <div className="pl-palette-list">
        {groups.length === 0 && <p className="pl-muted">没有找到「{query.trim()}」</p>}
        {groups.map(([category, items]) => (
          <section key={category} aria-label={category}>
            <h3>{category}</h3>
            {items.map((p) => {
              const blocked = !fitsLimits(p, limits);
              return (
                <button
                  key={p.id}
                  type="button"
                  className="pl-item"
                  aria-pressed={p.id === chosen}
                  disabled={blocked}
                  data-unplaceable={blocked ? "true" : undefined}
                  title={blocked ? "物件尺寸超过编辑器上限，不能放置" : undefined}
                  onClick={() => {
                    if (!fitsLimits(p, limits)) return;
                    session.choose(p.id);
                    onChoose();
                  }}
                >
                  <Footprint placeable={p} />
                  <span className="pl-item-name">{p.name}</span>
                  {blocked && <span className="pl-muted">超过编辑器上限，不能放置</span>}
                  <span className="pl-num" title="宽 × 高 × 深">
                    {p.size.x}×{p.size.y}×{p.size.z}
                  </span>
                </button>
              );
            })}
          </section>
        ))}
      </div>
    </div>
  );
}
