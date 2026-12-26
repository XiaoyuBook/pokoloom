import type { Catalog, Placeable } from "./catalog";

/** 盖一间小屋用得上的东西，每一项按先后尝试几个词。 */
const WISHES: readonly (readonly RegExp[])[] = [
  [/^草.*(草皮|方块)$/, /草皮/],
  [/^木地板$/, /木.*(地板|板)/],
  [/^方形砖$|^砖块墙$/, /砖/],
  [/^木围栏$/, /围栏|栅栏|篱笆/],
  [/木.*门/, /门$/],
  [/玻璃窗/, /窗/],
  [/圆木桌|^木桌/, /桌/],
  [/路灯/, /灯笼|灯/],
  [/野树$/, /树$/],
];

/** 快捷栏一开始放什么：先挑常用的建材和摆设，挑不满时按目录顺序补。 */
export function starterItems(catalog: Catalog, count: number): string[] {
  const all = [...catalog.placeables.values()];
  const chosen = new Set<string>();
  const add = (p: Placeable | undefined) => {
    if (p && chosen.size < count) chosen.add(p.id);
    return p !== undefined;
  };
  for (const wish of WISHES) {
    wish.some((word) => add(all.find((p) => !chosen.has(p.id) && word.test(p.name))));
  }
  for (const p of all) {
    if (chosen.size >= count) break;
    chosen.add(p.id);
  }
  return [...chosen];
}
