import { useMemo, useState } from "react";
import type { EditorSession, Placeable } from "../core";
import { useSession } from "./useSession";

/** 俯视占地的缩略图，比例取自目录尺寸，粗边表示正面。 */
function Footprint({ placeable: { size } }: { placeable: Placeable }) {
  const unit = 22 / Math.max(size.x, size.z, 2);
  const [w, d] = [size.x * unit, size.z * unit];
  const [x, y] = [(28 - w) / 2, (28 - d) / 2];
  const inner = [
    ...Array.from({ length: size.x - 1 }, (_, i) => `M${x + (i + 1) * unit} ${y}v${d}`),
    ...Array.from({ length: size.z - 1 }, (_, i) => `M${x} ${y + (i + 1) * unit}h${w}`),
  ].join("");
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
            {items.map((p) => (
              <button
                key={p.id}
                type="button"
                className="pl-item"
                aria-pressed={p.id === chosen}
                onClick={() => {
                  session.choose(p.id);
                  onChoose();
                }}
              >
                <Footprint placeable={p} />
                <span className="pl-item-name">{p.name}</span>
                <span className="pl-num" title="宽 × 深 × 高">
                  {p.size.x}×{p.size.z}×{p.size.y}
                </span>
              </button>
            ))}
          </section>
        ))}
      </div>
    </div>
  );
}
