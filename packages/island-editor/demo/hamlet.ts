import { type Catalog, type Draft, EditorSession, type Placeable, type Rotation, vec } from "../src";

// 在示意小岛上搭好的小村庄，用来看成品的样子。按平常的叫法和大小到目录里找物件，找不到的跳过。

/** 中央草地的地面高度。 */
const G = 6;

export function hamlet(catalog: Catalog): EditorSession {
  const session = EditorSession.island(catalog);
  const { plan } = session.state;
  const intact = [...catalog.placeables.values()].filter((p) => !/^(破|损坏|崩坏|生锈|枯萎)/.test(p.name));
  /** 名称里有这个词、大小也对的物件，按目录里的顺序。旧的坏的不要。 */
  const kinds = (word: RegExp, w = 1, h = 1, d = 1) =>
    intact.filter(({ name, size }) => word.test(name) && size.x === w && size.y === h && size.z === d);
  const pick = (word: RegExp, ...size: number[]) => kinds(word, ...size)[0];
  let steps = 0;

  const place = (drafts: readonly Draft[], what: string) => {
    if (drafts.length === 0) return;
    const { problems } = plan.commit([], drafts);
    if (problems[0]) console.warn(`${what}：${problems[0].message}`);
    else steps++;
  };
  type Item = Placeable | undefined;
  const put = (p: Item, x: number, y: number, z: number, rotation: Rotation = 0) => {
    if (p) place([{ placeableId: p.id, at: vec(x, y, z), rotation }], p.name);
  };
  const fill = (
    p: Item,
    [x, y, z]: readonly [number, number, number],
    [w, h, d]: readonly [number, number, number],
    keep: (x: number, y: number, z: number) => boolean = () => true,
    rotation: Rotation = 0,
  ) => {
    if (!p) return;
    const drafts: Draft[] = [];
    for (let i = 0; i < w * h * d; i++) {
      const at = vec(x + (i % w), y + Math.floor(i / (w * d)), z + (Math.floor(i / w) % d));
      if (keep(at.x, at.y, at.z)) drafts.push({ placeableId: p.id, at, rotation });
    }
    place(drafts, p.name);
  };

  const step = pick(/石.*楼梯/);
  const pane = pick(/玻璃窗/);
  const sconce = pick(/壁灯/);
  const door = pick(/木门/, 2, 2);
  const posts = ["下", "中", "上"].map((part) => pick(new RegExp(`木.*柱（${part}）`)));

  interface House {
    readonly at: readonly [x: number, z: number];
    readonly size: readonly [w: number, d: number];
    readonly base: Item;
    readonly wall: Item;
    readonly roof: Item;
  }
  /** 坐北朝南的人字顶小屋，一层地基，三层墙。 */
  const house = ({ at: [x, z], size: [w, d], base, wall, roof }: House) => {
    const mid = x + Math.floor(w / 2) - 1;
    const corner = (cx: number, cz: number) => (cx === x || cx === x + w - 1) && (cz === z || cz === z + d - 1);
    const edge = (cx: number, cz: number) => cx === x || cx === x + w - 1 || cz === z || cz === z + d - 1;
    const windows = new Set<string>();
    for (const wx of [x + 1, x + w - 2]) windows.add(`${wx},${z + d - 1}`);
    for (const wz of [z + 2, z + d - 3]) for (const wx of [x, x + w - 1]) windows.add(`${wx},${wz}`);
    fill(base, [x, G, z], [w, 1, d]);
    fill(wall, [x, G + 1, z], [w, 3, d], (cx, cy, cz) => {
      if (!edge(cx, cz) || corner(cx, cz)) return false;
      if (cz === z + d - 1 && (cx === mid || cx === mid + 1) && cy < G + 3) return false;
      return !(cy === G + 2 && windows.has(`${cx},${cz}`));
    });
    posts.forEach((post, i) => fill(post, [x, G + 1 + i, z], [w, 1, d], (cx, _, cz) => corner(cx, cz)));
    for (const key of windows) {
      const [wx, wz] = key.split(",").map(Number) as [number, number];
      put(pane, wx, G + 2, wz, wz === z + d - 1 ? 0 : 90);
    }
    put(door, mid, G + 1, z + d - 1);
    for (const sx of [mid, mid + 1]) put(step, sx, G, z + d);
    // 屋顶四面各出檐一格。
    const half = Math.floor((d + 2) / 2);
    for (let i = 0; i < half; i++) {
      fill(roof, [x - 1, G + 3 + i, z + d - i], [w + 2, 1, 1]);
      fill(roof, [x - 1, G + 3 + i, z - 1 + i], [w + 2, 1, 1], undefined, 180);
      if (i === 0) continue;
      for (const gx of [x, x + w - 1]) {
        fill(wall, [gx, G + 3 + i, z + i], [1, 1, Math.max(0, d - i * 2)]);
      }
    }
    put(sconce, mid - 1, G + 2, z + d);
  };

  // 两间屋子。
  house({
    at: [83, 73],
    size: [9, 8],
    base: pick(/^石.*砖$/),
    wall: pick(/泥墙/),
    roof: pick(/斜.*屋顶砖/),
  });
  house({
    at: [101, 72],
    size: [8, 6],
    base: pick(/木地板/),
    wall: pick(/木墙/),
    roof: pick(/斜.*屋瓦/),
  });
  // 屋里的陈设，按层查看时看得到。
  const stool = pick(/木椅/);
  put(pick(/床/, 2, 1, 2), 85, G + 1, 74);
  put(pick(/木桌/), 88, G + 1, 77);
  for (const [x, r] of [[87, 90], [89, 270]] as const) put(stool, x, G + 1, 77, r);
  put(pick(/书架/, 2, 2), 88, G + 1, 74);
  put(pick(/沙发/, 2), 104, G + 1, 73);
  put(pick(/矮柜/, 2), 102, G + 1, 73);

  // 小路和小广场。
  const [stone, boards] = [pick(/踏脚石/), pick(/木板路/)];
  const [bench, lamp] = [pick(/长椅/, 2), pick(/路灯/, 1, 3)];
  for (let z = 82; z < 92; z++) put(z % 2 ? stone : boards, 87, G, z);
  fill(pick(/石地板/), [92, G, 86], [9, 1, 9], (x, _, z) => Math.hypot(x - 96, z - 90) < 4.6);
  put(pick(/喷泉/, 1, 3), 96, G + 1, 90);
  put(bench, 95, G + 1, 87);
  put(bench, 95, G + 1, 93, 180);
  for (const [x, z] of [[93, 88], [99, 88], [93, 92], [99, 92]] as const) put(lamp, x, G + 1, z);
  for (const [x, z] of [[91, 90], [101, 90]] as const) put(step, x, G, z, x < 96 ? 90 : 270);

  // 菜园。
  const [gx, gz] = [78, 88];
  const [fence, soil] = [pick(/木围栏/), pick(/田地/)];
  fill(fence, [gx, G, gz], [8, 1, 1], (x) => x !== gx + 3 && x !== gx + 4);
  fill(fence, [gx, G, gz + 8], [8, 1, 1]);
  fill(fence, [gx - 1, G, gz], [1, 1, 9], undefined, 90);
  fill(fence, [gx + 8, G, gz], [1, 1, 9], undefined, 90);
  put(pick(/木栅门/, 2), gx + 3, G, gz);
  [/长成.*番茄/, /长成.*马铃薯/, /长成.*小麦/].map((word) => pick(word)).forEach((crop, row) => {
    fill(soil, [gx + 1, G, gz + 2 + row * 2], [6, 1, 1]);
    fill(crop, [gx + 1, G + 1, gz + 2 + row * 2], [6, 1, 1]);
  });

  // 露营地。
  put(pick(/帐篷/, 3, 2, 3), 107, G, 85, 270);
  put(pick(/营火/, 2, 2, 2), 104, G, 90);
  for (const [x, z, r] of [[103, 88, 0], [106, 93, 180], [102, 92, 90]] as const) put(stool, x, G, z, r);
  put(pick(/木桶/), 110, G, 88);
  put(pick(/^木箱/), 110, G, 89);

  // 树和花。
  const trees = kinds(/^..树$/, 1, 3);
  for (const [i, x, z] of [
    [0, 94, 76], [1, 97, 78], [1, 94, 81], [0, 112, 82], [2, 81, 84], [1, 112, 95], [0, 91, 98],
  ] as const) put(trees[i], x, G, z);
  const [hedge, flowers] = [pick(/花篱$/), kinds(/的花$/)];
  for (let x = 83; x < 92; x++) if (x < 86 || x > 88) put(hedge, x, G, 82);
  for (const [x, z] of [[99, 82], [100, 83], [98, 84], [90, 85], [91, 84], [103, 82], [104, 83]] as const) {
    put(flowers[x % 2], x, G, z);
  }

  // 沙滩。
  const [parasol, lounger] = [pick(/阳伞/, 1, 2), pick(/沙滩椅/, 1, 1, 2)];
  for (const [p, x, z] of [
    [parasol, 80, 128], [lounger, 78, 128], [lounger, 82, 128], [parasol, 88, 130],
    [pick(/躺椅/, 1, 1, 2), 90, 130], [pick(/独木舟/, 2), 84, 134], [pick(/沙包/), 86, 127],
  ] as const) put(p, x, plan.terrain.standing(x, z), z);

  plan.squash(steps);
  return session;
}
