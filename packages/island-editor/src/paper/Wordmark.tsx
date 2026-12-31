/** 四个 o 是四个齿孔，其余是线。数字是这个字要往右挪多少。 */
const LETTERS: readonly (readonly [path: string | null, width: number])[] = [
  ["M9 100V9H27A19.5 19.5 0 0 1 27 48H9", 56],
  [null, 54],
  ["M9 100V-4M46 36L12 70M25 58L49 104", 54],
  [null, 54],
  ["M9 0V91H46", 50],
  [null, 54],
  [null, 54],
  ["M9 100V42M9 62A15 15 0 0 1 38 62V100M38 62A15 15 0 0 1 67 62V100", 78],
];

/** 字标。竖着印在邮票边上时从下往上读。 */
export function Wordmark({ size, upright = false }: { size: number; upright?: boolean }) {
  let x = 0;
  const marks = LETTERS.map(([path, width], i) => {
    const at = x;
    x += width + (path ? 5 : 2);
    return path ? (
      <path key={i} transform={`translate(${at})`} d={path} fill="none" stroke="currentColor" strokeWidth="17" />
    ) : (
      <circle key={i} className="pl-wordmark-hole" cx={at + width / 2 - 1} cy="71" r="21" />
    );
  });
  const width = x - 5;
  const length = Math.round((width * size) / 10) / 10;
  return (
    <svg
      className="pl-wordmark"
      viewBox={upright ? `0 0 100 ${width}` : `0 0 ${width} 100`}
      width={upright ? size : length}
      height={upright ? length : size}
      role="img"
      aria-label="PokoLoom"
    >
      <g transform={upright ? `rotate(-90) translate(${-width})` : undefined}>{marks}</g>
    </svg>
  );
}
