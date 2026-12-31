/** 图标：24 格，实心几何块。有体积的东西用同一套三面明暗，颜色跟着文字走。 */
const LINE = { fill: "none", stroke: "currentColor" };

const SHAPES = {
  home: (
    <>
      <path d="M12 4.2A7.8 7.8 0 1 1 4.6 9.6" {...LINE} strokeWidth={2.6} />
      <path d="M13.4 .2V8.2L7.2 4.2Z" />
      <circle cx={12} cy={12} r={2.5} />
    </>
  ),
  rotate: (
    <>
      <path d="M12 4.2A7.8 7.8 0 1 0 19.4 9.6" {...LINE} strokeWidth={2.6} />
      <path d="M10.6 .2V8.2L16.8 4.2Z" />
    </>
  ),
  top: (
    <>
      <path d="M12 2L22 7.2 12 12.4 2 7.2Z" />
      <path d="M3.2 11V16.4L12 21 20.8 16.4V11M12 15.4V21" {...LINE} strokeWidth={2.2} />
    </>
  ),
  quality: (
    <>
      <path d="M12 1.6L14.6 9.4 22.4 12 14.6 14.6 12 22.4 9.4 14.6 1.6 12 9.4 9.4Z" />
      <path d="M19.4 1.4L20.4 3.6 22.6 4.6 20.4 5.6 19.4 7.8 18.4 5.6 16.2 4.6 18.4 3.6Z" />
    </>
  ),
  pace: (
    <>
      <path d="M3.6 18.4A9.6 9.6 0 1 1 20.4 18.4" {...LINE} strokeWidth={2.6} />
      <path d="M17.4 7.2L13.8 15.2A2.4 2.4 0 1 1 10.4 12.6Z" />
    </>
  ),
  tree: (
    <>
      <circle cx={12} cy={8.8} r={7.3} />
      <path d="M10.4 15h3.2v7.5h-3.2z" />
    </>
  ),
  bare: (
    <>
      <circle cx={12} cy={8.8} r={6.2} {...LINE} strokeWidth={2.2} />
      <path d="M10.7 15h2.6v7.5h-2.6z" />
    </>
  ),
  sun: (
    <>
      <circle cx={12} cy={12} r={5.2} />
      <path d="M10.8 .8h2.4L12.9 4.6h-1.8z" transform="rotate(0 12 12)" />
      <path d="M10.8 .8h2.4L12.9 4.6h-1.8z" transform="rotate(45 12 12)" />
      <path d="M10.8 .8h2.4L12.9 4.6h-1.8z" transform="rotate(90 12 12)" />
      <path d="M10.8 .8h2.4L12.9 4.6h-1.8z" transform="rotate(135 12 12)" />
      <path d="M10.8 .8h2.4L12.9 4.6h-1.8z" transform="rotate(180 12 12)" />
      <path d="M10.8 .8h2.4L12.9 4.6h-1.8z" transform="rotate(225 12 12)" />
      <path d="M10.8 .8h2.4L12.9 4.6h-1.8z" transform="rotate(270 12 12)" />
      <path d="M10.8 .8h2.4L12.9 4.6h-1.8z" transform="rotate(315 12 12)" />
    </>
  ),
  moon: <path d="M13.8 2.4A9.8 9.8 0 1 0 21.6 14.6 8.2 8.2 0 0 1 13.8 2.4Z" />,
  place: (
    <>
      <path fillOpacity={0.42} d="M12 1.4L18.61 5.2L12 9L5.39 5.2Z" />
      <path fillOpacity={0.72} d="M5.39 5.81L11.7 9.46V16.6L5.39 12.8Z" />
      <path d="M18.61 5.81L12.3 9.46V16.6L18.61 12.8Z" />
      <path d="M2.5 21.4H21.5" {...LINE} strokeWidth={2.6} />
    </>
  ),
  area: (
    <>
      <path fillOpacity={0.42} d="M12 2.2L16.7 4.9 12 7.6 7.3 4.9ZM17.6 5.4L22.3 8.1 17.6 10.8 12.9 8.1ZM6.4 5.4L11.1 8.1 6.4 10.8 1.7 8.1ZM12 8.6L16.7 11.3 12 14 7.3 11.3Z" />
      <path fillOpacity={0.72} d="M1.5 9.4L11.6 15.2V21L1.5 15.2Z" />
      <path d="M22.5 9.4L12.4 15.2V21L22.5 15.2Z" />
    </>
  ),
  select: (
    <>
      <path d="M3 8.4V3H8.4M13.6 3H19V8.4M3 13.6V19H8.4" {...LINE} strokeWidth={2.6} />
      <path d="M10.6 10.2L22.6 15 17.2 17.2 15 22.6Z" />
    </>
  ),
  erase: (
    <>
      <path d="M14 2.6L21.6 10.2 16 15.8 8.4 8.2Z" />
      <path fillOpacity={0.5} d="M7.6 9L15.2 16.6 11.8 20H7.4L2.6 15.2V14Z" />
      <path d="M13.6 21.4H21.6" {...LINE} strokeWidth={2.4} />
    </>
  ),
  undo: (
    <>
      <path d="M8 19.4H14.4A5.6 5.6 0 0 0 14.4 8.2H7" {...LINE} strokeWidth={2.8} />
      <path d="M9.6 2.4V14L2 8.2Z" />
    </>
  ),
  redo: (
    <>
      <path d="M16 19.4H9.6A5.6 5.6 0 0 1 9.6 8.2H17" {...LINE} strokeWidth={2.8} />
      <path d="M14.4 2.4V14L22 8.2Z" />
    </>
  ),
  surface: (
    <>
      <path fillOpacity={0.45} d="M1.5 21.5V16H8.5V12.2H22.5V21.5Z" />
      <path d="M11 2.6H20V11.4H11Z" />
    </>
  ),
  layers: (
    <>
      <path fillOpacity={0.42} d="M12 1.6L21.6 6 12 10.4 2.4 6Z" />
      <path d="M2.4 10.6L12 15 21.6 10.6V13.8L12 18.2 2.4 13.8Z" />
      <path fillOpacity={0.42} d="M2.4 16L12 20.4 21.6 16V18.4L12 22.8 2.4 18.4Z" />
    </>
  ),
  find: (
    <>
      <circle cx={10} cy={10} r={6.6} {...LINE} strokeWidth={2.6} />
      <path d="M15 15L21.4 21.4" {...LINE} strokeWidth={3.4} />
    </>
  ),
  fold: (
    <>
      <path fillOpacity={0.45} d="M3 3H21L18.6 9.4H5.4Z" />
      <path d="M5.4 10.6H18.6L21 17H3Z" />
      <path d="M3 20.6H21" {...LINE} strokeWidth={2.2} />
    </>
  ),
  tuck: (
    <>
      <path d="M2 12H15M9.6 5.6 16 12 9.6 18.4" {...LINE} strokeWidth={2.8} />
      <path d="M19 3h3v18h-3z" />
    </>
  ),
  swap: (
    <>
      <path d="M12.6 8.6H2.4V20.6H17.4V13.4" {...LINE} strokeWidth={2.2} />
      <path d="M13.2 2.4H22V10.8H13.2Z" />
    </>
  ),
  pad: <path fillRule="evenodd" d="M7 5.4H17A6 6 0 0 1 22.9 10.6L23.6 15.6A3.2 3.2 0 0 1 17.8 17.9L16 15.4H8L6.2 17.9A3.2 3.2 0 0 1 .4 15.6L1.1 10.6A6 6 0 0 1 7 5.4ZM6.3 7.8V9.3H4.8V11.3H6.3V12.8H8.3V11.3H9.8V9.3H8.3V7.8ZM15 11.6A1.35 1.35 0 1 0 15 8.9 1.35 1.35 0 0 0 15 11.6ZM18.4 11.6A1.35 1.35 0 1 0 18.4 8.9 1.35 1.35 0 0 0 18.4 11.6Z" />,
  blocks: (
    <>
      <path fillOpacity={0.42} d="M7.2 9L12.59 12.1L7.2 15.2L1.81 12.1Z" />
      <path fillOpacity={0.72} d="M1.81 12.6L6.95 15.57V21.4L1.81 18.3Z" />
      <path d="M12.59 12.6L7.45 15.57V21.4L12.59 18.3Z" />
      <path fillOpacity={0.42} d="M16.8 9L22.19 12.1L16.8 15.2L11.41 12.1Z" />
      <path fillOpacity={0.72} d="M11.41 12.6L16.55 15.57V21.4L11.41 18.3Z" />
      <path d="M22.19 12.6L17.05 15.57V21.4L22.19 18.3Z" />
      <path fillOpacity={0.42} d="M12 0.6L17.39 3.7L12 6.8L6.61 3.7Z" />
      <path fillOpacity={0.72} d="M6.61 4.2L11.75 7.17V13L6.61 9.9Z" />
      <path d="M17.39 4.2L12.25 7.17V13L17.39 9.9Z" />
    </>
  ),
  screen: (
    <>
      <path d="M2.2 4.2H21.8V17.2H2.2Z" {...LINE} strokeWidth={2.2} />
      <path d="M3 14.4H21V17H3Z" />
      <circle cx={14.6} cy={9.4} r={2.9} />
      <path d="M13.9 11.6H15.3V15H13.9Z" />
      <path d="M7.6 20.2H16.4V22.4H7.6Z" />
    </>
  ),
  chip: (
    <>
      <path fillRule="evenodd" d="M6.6 2.6H17.4V21.4H6.6ZM10.9 8.4V10.9H8.4V13.1H10.9V15.6H13.1V13.1H15.6V10.9H13.1V8.4Z" />
      <path d="M1.6 6H5.2M1.6 10H5.2M1.6 14H5.2M1.6 18H5.2M18.8 6H22.4M18.8 10H22.4M18.8 14H22.4M18.8 18H22.4" {...LINE} strokeWidth={2.2} />
    </>
  ),
  back: <path d="M14.6 3.4L6 12 14.6 20.6 17 18.2 10.8 12 17 5.8Z" />,
  down: <path d="M3.4 7.6L12 16.2 20.6 7.6 18.4 5.4 12 11.8 5.6 5.4Z" />,
  file: <path fillRule="evenodd" d="M4.5 2H14.2L19.5 7.3V22H4.5ZM7.6 11H16.4V13.2H7.6ZM7.6 15.4H13.4V17.6H7.6Z" />,
  remove: (
    <>
      <path fillOpacity={0.5} d="M5.2 8.6H18.8L17.4 22H6.6Z" />
      <path d="M8.6 1.8H15.4V4H21.6V7H2.4V4H8.6Z" />
    </>
  ),
  close: <path d="M4.2 4.2L19.8 19.8M19.8 4.2L4.2 19.8" {...LINE} strokeWidth={3} />,
  forward: <path d="M9.4 3.4L18 12 9.4 20.6 7 18.2 13.2 12 7 5.8Z" />,
  up: <path d="M3.4 16.4L12 7.8 20.6 16.4 18.4 18.6 12 12.2 5.6 18.6Z" />,
  unfold: (
    <>
      <path d="M3 1.8H21L18.6 8.2H5.4Z" />
      <path fillOpacity={0.45} d="M5.4 9.2H18.6L21 15.6H3Z" />
      <path d="M21 16.4H3L5.4 22.6H18.6Z" />
    </>
  ),
  pack: (
    <>
      <path fillOpacity={0.45} d="M2.4 7.6H21.6V21.6H2.4Z" />
      <path d="M2.4 7.6L5.2 2.4H18.8L21.6 7.6V9.4H14.2V13H9.8V9.4H2.4Z" />
    </>
  ),
} as const;
export type IconName = keyof typeof SHAPES;

export function Icon({ name, size }: { name: IconName; size?: number }) {
  return (
    <svg
      className="pl-icon"
      viewBox="0 0 24 24"
      fill="currentColor"
      aria-hidden="true"
      {...(size !== undefined && { style: { width: size, height: size } })}
    >
      {SHAPES[name]}
    </svg>
  );
}
