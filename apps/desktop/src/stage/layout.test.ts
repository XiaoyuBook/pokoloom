import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { PAPER, PEEK, SHEET, arrange, other } from "./layout";
import type { Box, Lead, Size, StageLayout } from "./layout";

interface Scene {
  readonly window: Size;
  readonly lead: Lead;
  readonly tucked: boolean;
  readonly layout: StageLayout;
}
const every20 = (from: number, to: number, ...more: number[]) => [
  ...Array.from({ length: (to - from) / 20 + 1 }, (_, i) => from + i * 20),
  ...more,
];
/** 从最小的窗口到 4K 屏，很高的、很扁的都有。另外加上排版换写法的前一个像素。 */
const scenes: Scene[] = every20(420, 3840, 559, 759, 899).flatMap((width) =>
  every20(520, 2160, 619).flatMap((height) =>
    (["island", "game"] as const).flatMap((lead) =>
      [false, true].map((tucked) => ({
        window: { width, height },
        lead,
        tucked,
        layout: arrange({ width, height }, lead, tucked),
      })),
    ),
  ),
);
const open = scenes.filter(({ tucked }) => !tucked);
const playing = scenes.filter(({ lead }) => lead === "game");

/** 逐个检查，列出头几个不成立的窗口。`check` 说出哪里不对。 */
function everywhere(among: readonly Scene[], check: (scene: Scene) => string | false | null): void {
  const wrong = among.flatMap((scene) => {
    const what = check(scene);
    const { window, lead, tucked } = scene;
    return what ? [`${window.width}×${window.height}，${lead} 做主角${tucked ? "，小图收起" : ""}：${what}`] : [];
  });
  expect(among).not.toEqual([]);
  expect({ count: wrong.length, first: wrong.slice(0, 5) }).toEqual({ count: 0, first: [] });
}

const right = (box: Box) => box.x + box.width;
const bottom = (box: Box) => box.y + box.height;
const near = (a: number, b: number) => Math.abs(a - b) < 0.01;
function overlap(a: Box, b: Box): string | null {
  const width = Math.min(right(a), right(b)) - Math.max(a.x, b.x);
  const height = Math.min(bottom(a), bottom(b)) - Math.max(a.y, b.y);
  return width > 0.01 && height > 0.01 ? `重叠 ${width.toFixed(1)}×${height.toFixed(1)}` : null;
}

/** 角上的东西实际有多大，以样式表为准。 */
const style = document.createElement("style");
style.textContent = readFileSync("src/desk/desk.css", "utf8");
document.head.append(style);
const sizes = new Map<number, (selector: string, property: string) => number>();
function sizesAt(width: number) {
  const known = sizes.get(width);
  if (known) return known;
  const rules = [...style.sheet!.cssRules].flatMap((rule) => {
    const limit = /^\(max-width: (\d+)px\)$/.exec((rule as CSSMediaRule).media?.mediaText ?? "")?.[1];
    return limit && width <= Number(limit) ? [...(rule as CSSMediaRule).cssRules] : [rule];
  }) as CSSStyleRule[];
  const found = new Map<string, number>();
  const px = (selector: string, property: string) => {
    const key = `${selector} ${property}`;
    if (!found.has(key)) {
      const last = rules.findLast((rule) => rule.selectorText === selector && rule.style.getPropertyValue(property) !== "");
      found.set(key, parseFloat(last!.style.getPropertyValue(property)));
    }
    return found.get(key)!;
  };
  sizes.set(width, px);
  return px;
}
const CORNERS = ["票签", "手柄", "急停"] as const;
function corner({ window: { width, height }, lead }: Scene): Record<(typeof CORNERS)[number], Box> {
  const px = sizesAt(width);
  // 看游戏时票签缩成一小排。第一枚比后面两枚宽。
  const row = lead === "game" ? ".pl-app-desk[data-small]" : ".pl-app-desk";
  const ticket = lead === "game" ? `${row} .pl-app-ticket` : ".pl-app-ticket";
  const place = (x: number, base: string, wide: number, tall: number) => ({
    x,
    y: height - px(base, "bottom") - tall,
    width: wide,
    height: tall,
  });
  const stop = px(".pl-app-estop", "width");
  const pad = px(".pl-app-pad", "width");
  const edge = width - px(".pl-app-hand", "right") - stop;
  return {
    票签: place(
      px(".pl-app-desk", "left"),
      ".pl-app-desk",
      px(`${row} > .pl-app-ticket`, "width") + px(ticket, "width") * 2,
      px(ticket, "height"),
    ),
    手柄: place(edge - px(".pl-app-hand", "gap") - pad, ".pl-app-hand", pad, px(".pl-app-pad", "height")),
    急停: place(edge, ".pl-app-hand", stop, px(".pl-app-estop", "height")),
  };
}

// 后面拿它们的位置和画面比，先要它们自己站得开。
it("票签、手柄和急停彼此不重叠，都在窗口里", () => {
  everywhere(playing, (scene) => {
    const { 票签, 手柄, 急停 } = corner(scene);
    const inside = 票签.x >= 0 && right(急停) <= scene.window.width;
    return overlap(票签, 手柄) ?? overlap(手柄, 急停) ?? (!inside && "出了窗口");
  });
});

// 浮窗由 Rust 摆放，弹在「手柄」按钮上面，也不盖住急停。
it("Rust 端记着的右下角大小，和样式表一致", () => {
  const rust = readFileSync("src-tauri/src/placement.rs", "utf8");
  const [, wide, tall] = /const HAND: \(f64, f64\) = \(([\d.]+), ([\d.]+)\);/.exec(rust)!;
  const px = sizesAt(1280);
  const [hand, stop, pad] = [".pl-app-hand", ".pl-app-estop", ".pl-app-pad"];
  expect(Number(wide)).toBe(px(hand, "right") + px(stop, "width") + px(hand, "gap") + px(pad, "width"));
  expect(Number(tall)).toBe(px(hand, "bottom") + Math.max(px(stop, "height"), px(pad, "height")));
});

describe("小图", () => {
  it("连同四周的纸，完全在窗口里", () => {
    everywhere(open, ({ window, layout: { card, paper } }) => {
      const inside = paper.x >= 0 && paper.y >= 0 && right(paper) <= window.width && bottom(paper) <= window.height;
      const around =
        near(card.x - paper.x, PAPER.edge) &&
        near(card.y - paper.y, PAPER.edge) &&
        right(paper) - right(card) >= PAPER.edge - 0.01 &&
        near(bottom(paper) - bottom(card), PAPER.caption);
      return !inside ? `纸在 ${JSON.stringify(paper)}` : !around && "纸没有围住画面";
    });
  });
  it.each(CORNERS)("不碰%s", (name) => {
    everywhere(scenes, (scene) => overlap(scene.layout.paper, corner(scene)[name]));
  });
  it("画面的长宽比和铺满时一样，缩放比例就是两者大小之比", () => {
    everywhere(scenes, ({ lead, layout: { card, full, scales } }) => {
      const [box, scale] = [full[other(lead)], scales[other(lead)]];
      const fits = near(card.width, box.width * scale) && near(card.height, box.height * scale);
      return !(fits && scale > 0 && scale < 1) && `铺满 ${box.width}×${box.height}，缩到 ${card.width}×${card.height}，比例 ${scale}`;
    });
  });
  it("旁边或下面放得下，就不挡游戏画面", () => {
    everywhere(open, (scene) => {
      const { window, lead, layout } = scene;
      const { paper, full } = layout;
      if (lead !== "game" || !overlap(paper, full.game)) return null;
      const margin = window.width - right(paper);
      const beside = window.width - full.game.width >= paper.width + margin * 2;
      const below = bottom(full.game) + margin + paper.height <= corner(scene).急停.y;
      return (beside || below) && `${beside ? "旁边" : "下面"}放得下，却挡住了画面`;
    });
  });
  // 急停之后要看着游戏画面核对，字条不能盖住它。
  it("急停的字条排在小图左边，窄窗口里排在下面，不盖住它", () => {
    const stage = readFileSync("src/stage/stage.css", "utf8");
    const [least, share, most] = /--shot: clamp\((\d+)px, (\d+)vw, (\d+)px\)/.exec(stage)!.slice(1).map(Number);
    const rim = Number(/--card: calc\(var\(--shot\) \+ (\d+)px\)/.exec(stage)![1]);
    const under = Number(/top: calc\(var\(--shot\) \* 9 \/ 16 \+ (\d+)px\)/.exec(style.textContent!)![1]);
    everywhere(open, ({ window, lead, layout: { paper } }) => {
      if (lead !== "island") return null;
      const shot = Math.min(most!, Math.max(least!, (window.width * share!) / 100));
      return window.width <= 759
        ? bottom(paper) > (shot * 9) / 16 + under && "字条在小图下面，仍盖住了它"
        : paper.width > shot + rim + 0.01 && `样式表里的小图宽 ${shot + rim}，实际宽 ${paper.width}`;
    });
  });
});

describe("铺满时", () => {
  it("岛占满整个窗口", () => {
    everywhere(scenes, ({ window, layout }) => {
      const { x, y, width, height } = layout.full.island;
      return !(x === 0 && y === 0 && width === window.width && height === window.height) && JSON.stringify(layout.full.island);
    });
  });
  it("游戏画面是 16:9，不超出窗口，底下让出票签", () => {
    everywhere(playing, (scene) => {
      const { game } = scene.layout.full;
      const inside = game.x >= 0 && game.y === 0 && right(game) <= scene.window.width && bottom(game) <= corner(scene).票签.y;
      return !(near(game.width / game.height, 16 / 9) && inside) && JSON.stringify(game);
    });
  });
  it("游戏画面尽量大：和窗口一样宽，或者一直到票签上边", () => {
    everywhere(playing, (scene) => {
      const { game } = scene.layout.full;
      const spare = corner(scene).票签.y - bottom(game);
      return game.width < scene.window.width && spare > 16 && `左右还空着，底下也空着 ${spare.toFixed(1)}`;
    });
  });
});

// 岛的镜头按铺满时的大小取景。大小一变，互换时镜头就会动一下。
it("互换、收起小图，两张画面排版的大小和缩放比例都不变", () => {
  for (let i = 0; i < scenes.length; i += 4) {
    const [first, ...rest] = scenes.slice(i, i + 4).map(({ layout: { full, scales } }) => ({ full, scales }));
    for (const one of rest) expect(one).toEqual(first);
  }
});

it("小图收起后只露出一条，挡住的画面不到十分之一", () => {
  everywhere(
    scenes.filter(({ tucked }) => tucked),
    ({ window, lead, layout: { paper, full } }) => {
      const shown = window.width - paper.x;
      const covered = Math.max(0, right(full[lead]) - paper.x) / full[lead].width;
      return (!near(shown, PEEK) || paper.y < 0 || covered > 0.1) && `露出 ${shown}，挡住 ${(covered * 100).toFixed(1)}%`;
    },
  );
});

// 画面停了为什么、怎么办，都写在画面正中。
it("写在画面中间的说明，不会有一截压在小图底下", () => {
  everywhere(playing, ({ layout: { full: { game }, shade, paper } }) => {
    const sheet = { x: game.x, y: game.y + (game.height - SHEET) / 2, width: game.width - shade, height: SHEET };
    return overlap(sheet, paper) ?? (sheet.width < 220 && `只剩 ${sheet.width.toFixed(1)} 宽`);
  });
});
it("小图没有压到中间时，说明就在画面正中", () => {
  const centred = playing.filter(({ layout: { shade } }) => shade === 0);
  expect(centred.length).toBeGreaterThan(playing.length / 4);
  everywhere(playing, ({ layout: { full: { game }, shade, paper } }) => {
    const middle = { x: game.x, y: game.y + (game.height - SHEET) / 2, width: game.width, height: SHEET };
    return shade > 0 && !overlap(middle, paper) && `白白让开了 ${shade.toFixed(1)}`;
  });
});

describe("游戏画面下面的那行字", () => {
  it("紧接着画面，整行在窗口里，写得下几个字", () => {
    everywhere(playing, ({ window, layout: { line, full } }) => {
      const inside = line.x >= 0 && right(line) <= window.width && bottom(line) <= window.height;
      return !(near(line.y, bottom(full.game)) && inside && line.width >= 120 && line.height >= 24) && JSON.stringify(line);
    });
  });
  it.each(CORNERS)("不碰%s", (name) => {
    everywhere(playing, (scene) => overlap(scene.layout.line, corner(scene)[name]));
  });
  it.each([
    ["拿出来", false],
    ["收起", true],
  ])("小图%s时，不写到小图下面去", (_, tucked) => {
    everywhere(
      playing.filter((scene) => scene.tucked === tucked),
      ({ layout }) => overlap(layout.line, layout.paper),
    );
  });
});
