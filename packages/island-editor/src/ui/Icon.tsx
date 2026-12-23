const PATHS = {
  select: "M4 2.5 4 13l3-2.6L9 14l1.8-.9-2-3.5 4-.4z",
  place: "M8 2 13.5 5v6L8 14 2.5 11V5zM2.5 5 8 8l5.5-3M8 8v6",
  area: "M2.5 5.5v-3h3M10.5 2.5h3v3M13.5 10.5v3h-3M5.5 13.5h-3v-3M5 5h6v6H5z",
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
  list: "M3 4h10M3 8h10M3 12h10",
  close: "m4 4 8 8M12 4l-8 8",
} as const;

export function Icon({ name }: { name: keyof typeof PATHS }) {
  return (
    <svg className="pl-icon" viewBox="0 0 16 16" aria-hidden="true">
      <path d={PATHS[name]} />
    </svg>
  );
}
