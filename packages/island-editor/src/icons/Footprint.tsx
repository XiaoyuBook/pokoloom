const THUMBNAIL_SIZE = 22;

export function footprintThumbnail(size: { readonly x: number; readonly z: number }): {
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

interface Props {
  /** 0° 时的宽和深，单位为格。 */
  size: { readonly x: number; readonly z: number };
}

/** 没有图标时的样子：俯视占地的缩略图，比例取自目录尺寸，粗边表示正面。 */
export function Footprint({ size }: Props) {
  const { x, y, width: w, depth: d, grid: inner } = footprintThumbnail(size);
  return (
    <svg className="pl-footprint" viewBox="0 0 28 28" aria-hidden="true">
      <path className="pl-footprint-grid" d={inner} />
      <rect x={x} y={y} width={w} height={d} />
      <path className="pl-footprint-front" d={`M${x} ${y + d}h${w}`} />
    </svg>
  );
}
