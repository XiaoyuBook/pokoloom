const PATHS = {
  select: "M4 2.5 4 13l3-2.6L9 14l1.8-.9-2-3.5 4-.4z",
  place: "M8 2 13.5 5v6L8 14 2.5 11V5zM2.5 5 8 8l5.5-3M8 8v6",
  area: "M2.5 5.5v-3h3M10.5 2.5h3v3M13.5 10.5v3h-3M5.5 13.5h-3v-3M5 5h6v6H5z",
  erase: "M9.3 2.8 13.4 7l-6.3 6.3H4.4L2.6 11.5a1 1 0 0 1 0-1.4zM6 6.1l4.1 4.2M8 13.3h5.5",
  rotate: "M13 8a5 5 0 1 1-1.6-3.7M13 2v3h-3",
  remove: "M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.6 8.5h5.8l.6-8.5",
  undo: "M6 3 3 6l3 3M3 6h6.5a3.5 3.5 0 0 1 0 7H6",
  redo: "m10 3 3 3-3 3M13 6H6.5a3.5 3.5 0 0 0 0 7H10",
  create: "M3.5 2.5h6l3 3v8h-9zM8 6.5v4M6 8.5h4",
  open: "M8 2.5v7M5 6.5l3 3 3-3M3 11v2.5h10V11",
  save: "M8 9.5v-7M5 5.5l3-3 3 3M3 11v2.5h10V11",
  pack: "M2.5 2.5h11v11h-11zM2.5 8h11M8 2.5v11",
  home: "M2.5 8 8 3l5.5 5M4.5 7v6.5h7V7",
  top: "M2.5 2.5h11v11h-11zM8 5.5v5M5.5 8h5",
  list: "M2.5 2.5h4.5V7H2.5zM9 2.5h4.5V7H9zM2.5 9h4.5v4.5H2.5zM9 9h4.5v4.5H9z",
  island: "M1.5 12.5c1.2 1 2.2 1 3.3 0 1 1 2.1 1 3.2 0 1 1 2.1 1 3.2 0 1.1 1 2.1 1 3.3 0M3.2 10c.8-2.6 2.6-4 4.8-4s4 1.4 4.8 4M8 6V2.5M8 3.4c1-1 2.3-1 3 0-1 .9-2.1.9-3 0z",
  close: "m4 4 8 8M12 4l-8 8",
  back: "M8.5 3.5 4 8l4.5 4.5M4 8h9",
  forward: "M7.5 3.5 12 8l-4.5 4.5M12 8H3",
  up: "m3.5 10 4.5-4.5 4.5 4.5",
  down: "m3.5 6 4.5 4.5L12.5 6",
  surface: "M2 13.5h12M5 13.5v-6h6v6M8 2v3M6.5 3.8 8 5.3l1.5-1.5",
  tree: "M8 14V8.5M8 11l2.2-1.8M8 9.5C5 9.5 3.4 7.9 3.4 5.9S5 2 8 2s4.6 1.9 4.6 3.9S11 9.5 8 9.5M5.5 14h5",
  bare: "M8 14v-3M5.5 14h5M4 4.4a3.3 3.3 0 0 0-.6 1.5C3.4 7.9 5 9.5 8 9.5q.7 0 1.2-.1M6 2.4A6 6 0 0 1 8 2c3 0 4.6 1.9 4.6 3.9 0 .9-.3 1.7-.9 2.3M2.5 2.5l11 11",
  layers: "M8 2.5 14 5.5 8 8.5 2 5.5zM2.5 8.5 8 11.2l5.5-2.7M2.5 11.2 8 13.9l5.5-2.7",
} as const;
export type IconName = keyof typeof PATHS;

export function Icon({ name }: { name: IconName }) {
  return (
    <svg className="pl-icon" viewBox="0 0 16 16" aria-hidden="true">
      <path d={PATHS[name]} />
    </svg>
  );
}
