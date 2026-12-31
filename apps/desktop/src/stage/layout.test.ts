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
  // 伸到小图外面的那一截，会盖住旁边的按钮。
  it("写不下「画面已停」的全文时只留结论，不会写到小图外面", () => {
    const css = readFileSync("src/stage/stage.css", "utf8");
    const numbers = (rule: RegExp) => rule.exec(css)!.slice(1).map(Number) as [number, number, number];
    const [, side] = numbers(/\[data-small\] \.pl-app-card-word \{\s*padding: (\d+)px (\d+)px;/);
    const [above, beside, under] = numbers(/\[data-small\] \.pl-app-card-word\[data-old\] p \{\s*padding: (\d+)px (\d+)px (\d+)px;/);
    const [brief] = numbers(/@container pl-app-word \(width < (\d+)px\) \{[^@]*\.pl-app-card-word span \{\s*display: none;/);
    const [, detail] = /title: "画面已停",\s*detail: "([^"]+)"/.exec(readFileSync("src/stage/Game.tsx", "utf8"))!;
    const whole = open.filter(({ lead, layout: { card } }) => lead === "island" && card.width - side * 2 >= brief);
    everywhere(whole, ({ layout: { card } }) => {
      const lines = Math.ceil((detail!.length * 12) / (card.width - side * 2 - beside * 2));
      const height = above + 15 * 1.4 + lines * 12 * 1.45 + under;
      return height > card.height && `说明高 ${height.toFixed(1)}，小图只有 ${card.height.toFixed(1)}`;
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
});

describe("急停的字条", () => {
  const sheets = document.createElement("style");
  // 换成自定义属性，jsdom 才会原样留着 min()、clamp() 这样的写法。
  sheets.textContent = ["stage/stage", "desk/desk", "letters/letters"]
    .map((name) => readFileSync(`src/${name}.css`, "utf8"))
    .join("\n")
    .replace(/(?<=[;{]\s*)(top|right|bottom|left|width|max-height)(?=\s*:)/g, "--$1");
  document.head.append(sheets);
  interface Rule {
    readonly selector: string;
    readonly media: string;
    readonly style: CSSStyleDeclaration;
  }
  const list = (found: CSSRuleList, within = ""): Rule[] =>
    [...found].flatMap((rule) => {
      const { selectorText: selector, style, media, cssRules } = rule as CSSStyleRule & CSSMediaRule;
      return media ? list(cssRules, media.mediaText) : selector ? [{ selector, media: within, style }] : [];
    });
  const rules = list(sheets.sheet!.cssRules);
  const applies = (media: string, width: number) =>
    media === "" ||
    media.split(" and ").every((one) => {
      const [, side, limit] = /^\((min|max)-width: (\d+)px\)$/.exec(one) ?? [];
      return side === "min" ? width >= Number(limit) : side === "max" && width <= Number(limit);
    });
  const weight = ({ selector }: Rule) => selector.match(/[.[]/g)?.length ?? 0;
  /** 照着样式表算：这个元素的这一项在窗口里是多少像素。没有写时为 null。 */
  function length(element: Element, property: string, { width, height }: Size): number | null {
    const written = (at: Element | null, name: string): string | undefined => {
      const ours = rules.filter(
        ({ selector, media, style }) => style.getPropertyValue(name) !== "" && applies(media, width) && at!.matches(selector),
      );
      return ours.sort((a, b) => weight(a) - weight(b)).at(-1)?.style.getPropertyValue(name);
    };
    const inherited = (at: Element | null, name: string): string => written(at, name) ?? inherited(at!.parentElement, name);
    const expand = (text: string): string => text.replace(/var\((--[\w-]+)\)/g, (_, name) => `(${expand(inherited(element, name))})`);
    const value = written(element, `--${property}`);
    if (value === undefined || value === "auto" || value === "none") return null;
    const units: Record<string, number> = { px: 1, vw: width / 100, vh: height / 100 };
    const sum = expand(value)
      .replace(/([\d.]+)(px|vw|vh)/g, (_, amount, unit) => String(Number(amount) * units[unit]!))
      .replace(/\bcalc\(/g, "(")
      .replace(/\b(min|max)\(/g, "Math.$1(");
    const clamp = (least: number, wanted: number, most: number) => Math.min(most, Math.max(least, wanted));
    return new Function("clamp", `return ${sum}`)(clamp) as number;
  }

  /** 文字折成几行这里算不出来，是在浏览器里量的：说明最长的字条，和内容最少的信纸。 */
  const SLIP = 112;
  const SHORT = 194;
  const windows = [420, 479, 480, 559, 560, 759, 760, 899, 900, 1039, 1040, 1199, 1200, 1280, 1366, 1536, 1920, 2560, 3840].flatMap(
    (width) => [520, 640, 800, 1080, 2160].map((height) => ({ width, height })),
  );
  const papers = ["没有", "普通", "大张"] as const;
  /** 逐个窗口检查，列出头几个不成立的。 */
  function check(paper: (typeof papers)[number], wrong: (at: { window: Size; lead: Lead; slip: Box; letter: Element | null }) => string | null) {
    const found = (["island", "game"] as const).flatMap((lead) => {
      document.body.innerHTML = `<div class="pl-app" data-lead="${lead}"><div class="pl-app-desktop">${
        paper === "没有" ? "" : `<section class="pl-app-letter"${paper === "大张" ? " data-wide" : ""}></section>`
      }<nav class="pl-app-desk"${lead === "game" ? " data-small" : ""}></nav></div><div class="pl-app-slips"></div></div>`;
      const [slips, letter] = [document.querySelector(".pl-app-slips")!, document.querySelector(".pl-app-letter")];
      return windows.flatMap((window) => {
        const [top, width] = [length(slips, "top", window), length(slips, "width", window)!];
        const slip = {
          x: window.width - length(slips, "right", window)! - width,
          y: top ?? window.height - length(slips, "bottom", window)! - SLIP,
          width,
          height: SLIP,
        };
        const what =
          (slip.x < 0 ? "伸到窗口外面" : null) ??
          overlap(slip, corner({ window, lead, tucked: false, layout: arrange(window, lead) }).急停) ??
          wrong({ window, lead, slip, letter });
        return what ? [`${window.width}×${window.height}，${lead} 做主角：${what}`] : [];
      });
    });
    document.body.replaceChildren();
    expect(found).toEqual([]);
  }

  // 急停之后要看着游戏画面核对。
  it("平时不盖住小图里的游戏画面，也不盖住急停", () => {
    check("没有", ({ window, lead, slip }) => (lead === "island" ? overlap(slip, arrange(window, lead).paper) : null));
  });
  it.each(["普通", "大张"] as const)("打开%s信纸时，也不盖住信纸上的「收起」", (paper) => {
    check(paper, ({ window, slip, letter }) => {
      const [width, top, most] = [length(letter!, "width", window)!, length(letter!, "top", window), length(letter!, "max-height", window)];
      const foot = window.height - length(letter!, "bottom", window)!;
      // 长短不一的信纸，底边都在同一个地方。
      const tops = top === null ? [foot - SHORT, foot - Math.max(SHORT, most! / 2), foot - most!] : [top];
      const x = length(letter!, "left", window)! + width - 100;
      return tops.map((y) => overlap(slip, { x, y, width: 100, height: 40 })).find((one) => one !== null) ?? null;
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
