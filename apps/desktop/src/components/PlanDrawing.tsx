import { useId, useState } from "react";
import type { BlueprintView, Part, PartKind } from "../api";
import { count, size } from "../format";

const SHEET = { width: 600, height: 420, margin: 34, maxCell: 44 };
const MAX_GRID_LINES = 100;
const LEGEND: [PartKind, string][] = [
  ["fill", "填充"],
  ["entity", "物件"],
  ["zone_place", "可摆放区"],
  ["zone_keep", "保留区"],
  ["zone_must_be_empty", "须为空区"],
];

/** 从上往下看的分层平面图：横轴为 x，纵轴为 z，每次显示一层 y。 */
export function PlanDrawing({ plan }: { plan: BlueprintView }) {
  const id = useId();
  const [picked, setPicked] = useState<number | null>(null);
  const [, minY] = plan.bounds.min;
  const [, height] = plan.bounds.size;
  if (plan.bounds.size.includes(0)) {
    return <p className="pl-app-hint">蓝图范围的尺寸为零，画不出平面图。</p>;
  }
  const top = minY + height - 1;
  // 先看最低的、有东西的一层，只画了区域时看最低的区域。换蓝图后，上次选的层可能已不存在。
  const placed = plan.parts.filter(({ kind }) => !kind.startsWith("zone"));
  const lowest = (placed.length > 0 ? placed : plan.parts).reduce((least, { min }) => Math.min(least, min[1]), Infinity);
  const layer = Math.min(Math.max(picked ?? (lowest === Infinity ? minY : lowest), minY), top);
  const [minX, width] = usedSpan(plan, 0);
  const [minZ, depth] = usedSpan(plan, 2);
  const cropped = width < plan.bounds.size[0] || depth < plan.bounds.size[2];

  const { margin } = SHEET;
  const cell = Math.min((SHEET.width - margin * 2) / width, (SHEET.height - margin * 2) / depth, SHEET.maxCell);
  const w = width * cell;
  const d = depth * cell;
  const x = (value: number) => margin + (value - minX) * cell;
  const z = (value: number) => margin + (value - minZ) * cell;

  const step = tickStep(cell);
  const ticks = (from: number, length: number) =>
    Array.from({ length: Math.floor(length / step) + 1 }, (_, i) => from + i * step);
  const lines = (length: number) =>
    length <= MAX_GRID_LINES ? Array.from({ length: length - 1 }, (_, i) => (i + 1) * cell) : [];

  const parts = plan.parts.filter((p) => p.min[1] <= layer && layer < p.min[1] + (p.size?.[1] ?? 1));
  const zones = parts.filter((p) => p.kind.startsWith("zone"));
  const solids = parts.filter((p) => !p.kind.startsWith("zone"));
  const total = plan.fillCount + plan.entityCount + plan.zoneCount;
  // 没有画全时，没画的可能在图外，也可能就在这一层。
  const partial = total > plan.parts.length;

  return (
    <figure className="pl-app-sheet">
      <div className="pl-app-layer">
        <label htmlFor={`${id}-layer`}>高度层 y</label>
        {height === 1 ? (
          <span>{layer}（仅一层）</span>
        ) : (
          <>
            <input
              id={`${id}-layer`}
              type="range"
              min={minY}
              max={top}
              value={layer}
              onChange={(event) => setPicked(event.target.valueAsNumber)}
            />
            <output>
              {layer} / {top}
            </output>
          </>
        )}
      </div>
      <div className="pl-app-sheet-view">
        <svg
          viewBox={`0 0 ${w + margin * 2} ${d + margin * 2}`}
          style={{ maxWidth: (w + margin * 2) * 1.2 }}
          role="img"
          aria-label={`第 ${layer} 层平面图，本层${partial ? "画出" : "有"} ${solids.length} 处摆放`}
        >
          <defs>
            <pattern
              id={`${id}-hatch`}
              width="7"
              height="7"
              patternUnits="userSpaceOnUse"
              patternTransform="rotate(45)"
            >
              <path d="M0 0V7" className="pl-app-hatch" />
            </pattern>
            <clipPath id={`${id}-clip`}>
              <rect x={margin} y={margin} width={w} height={d} />
            </clipPath>
          </defs>
          <g className="pl-app-grid">
            {lines(width).map((at) => (
              <path key={`x${at}`} d={`M${margin + at} ${margin}v${d}`} />
            ))}
            {lines(depth).map((at) => (
              <path key={`z${at}`} d={`M${margin} ${margin + at}h${w}`} />
            ))}
          </g>
          <g clipPath={`url(#${id}-clip)`}>
            {solids.map((part, i) => (
              <Shape key={i} part={part} x={x} z={z} cell={cell} hatch={`url(#${id}-hatch)`} />
            ))}
            {zones.map((part, i) => (
              <Shape key={i} part={part} x={x} z={z} cell={cell} />
            ))}
          </g>
          <rect className="pl-app-frame" x={margin} y={margin} width={w} height={d} />
          <g className="pl-app-ticks">
            {ticks(minX, width).map((at) => (
              <g key={`x${at}`}>
                <path d={`M${x(at)} ${margin}v-6`} />
                <text x={x(at)} y={margin - 11} textAnchor="middle">
                  {at}
                </text>
              </g>
            ))}
            {ticks(minZ, depth).map((at) => (
              <g key={`z${at}`}>
                <path d={`M${margin} ${z(at)}h-6`} />
                <text x={margin - 10} y={z(at) + 4} textAnchor="end">
                  {at}
                </text>
              </g>
            ))}
            <text x={margin + w + 14} y={margin - 11}>
              x
            </text>
            <text x={margin - 10} y={margin + d + 22} textAnchor="end">
              z
            </text>
          </g>
        </svg>
      </div>
      <figcaption>
        <ul className="pl-app-legend">
          {LEGEND.filter(([kind]) => plan.zoneCount > 0 || !kind.startsWith("zone")).map(([kind, label]) => (
            <li key={kind}>
              <svg width="38" height="16" aria-hidden="true">
                <rect
                  className="pl-app-part"
                  data-kind={kind}
                  x="1"
                  y="1"
                  width="36"
                  height="14"
                  fill={kind === "fill" ? `url(#${id}-hatch)` : undefined}
                />
              </svg>
              {label}
            </li>
          ))}
        </ul>
        {partial && (
          <p className="pl-app-hint">
            内容较多，只画出前 {count(plan.parts.length)} 处，共 {count(total)} 处。
          </p>
        )}
        {cropped && (
          <p className="pl-app-hint">{partial ? "图上是画出的这些所在的一片。" : "只画出有东西的这一片。"}</p>
        )}
        <dl className="pl-app-title-block">
          <div className="pl-app-wide">
            <dt>蓝图</dt>
            <dd className="pl-app-file">{plan.fileName}</dd>
          </div>
          <div>
            <dt>素材目录</dt>
            <dd className="pl-app-file">{plan.catalogId}</dd>
          </div>
          <div>
            <dt>目录版本</dt>
            <dd className="pl-app-file">{plan.catalogVersion}</dd>
          </div>
          <div>
            <dt>范围（宽 × 高 × 深）</dt>
            <dd>{size(plan.bounds.size)} 格</dd>
          </div>
        </dl>
      </figcaption>
    </figure>
  );
}

interface ShapeProps {
  part: Part;
  x: (value: number) => number;
  z: (value: number) => number;
  cell: number;
  hatch?: string;
}

function Shape({ part, x, z, cell, hatch }: ShapeProps) {
  const left = x(part.min[0]);
  const top = z(part.min[2]);
  const title = <title>{part.name ? `${part.label}：${part.name}` : part.label}</title>;
  if (!part.size) {
    // 尺寸未知：只标出落点，不猜占地。
    const arm = Math.min(cell, 16) / 2;
    const mid = cell / 2;
    return (
      <path
        className="pl-app-unknown"
        d={`M${left + mid - arm} ${top + mid}h${arm * 2}M${left + mid} ${top + mid - arm}v${arm * 2}`}
      >
        {title}
      </path>
    );
  }
  // 极小的占地至少画 1 像素；内缩让相邻物件的边线分开。
  const inset = Math.min(cell * 0.06, 2);
  const span = (cells: number) => (cells > 0 ? Math.max(cells * cell - inset * 2, 1) : 0);
  return (
    <rect
      className="pl-app-part"
      data-kind={part.kind}
      x={left + inset}
      y={top + inset}
      width={span(part.size[0])}
      height={span(part.size[2])}
      fill={part.kind === "fill" ? hatch : undefined}
    >
      {title}
    </rect>
  );
}

/** 有东西的一段，两头各多留几格，不超出蓝图范围。什么都没有时是整个范围。 */
function usedSpan({ parts, bounds }: BlueprintView, axis: 0 | 2): [from: number, length: number] {
  const least = bounds.min[axis];
  const most = least + bounds.size[axis];
  const spans = parts.map(({ min, size }) => [min[axis], min[axis] + (size?.[axis] ?? 1)] as const);
  const from = Math.max(least, spans.reduce((edge, [start]) => Math.min(edge, start), Infinity) - 3);
  const to = Math.min(most, spans.reduce((edge, [, end]) => Math.max(edge, end), -Infinity) + 3);
  return from < to ? [from, to - from] : [least, most - least];
}

/** 刻度间隔取 1、2、5 的十进倍数，相邻数字至少隔 32 像素。 */
function tickStep(cell: number): number {
  for (let base = 1; ; base *= 10) {
    for (const factor of [1, 2, 5]) {
      if (base * factor * cell >= 32) return base * factor;
    }
  }
}
