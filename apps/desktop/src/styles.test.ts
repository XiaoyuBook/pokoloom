import { readFileSync, readdirSync } from "node:fs";
import { GamepadSession } from "@pokoloom/virtual-gamepad";
import { cleanup, render } from "@testing-library/react";
import { createElement } from "react";
import { afterEach, describe, expect, it } from "vitest";
import { DeviceController } from "./api";
import { Slips } from "./desk/Slips";

afterEach(cleanup);

/** 主窗口用到的三处源码。它们的样式都在同一张页面上生效。 */
const SOURCES = {
  desktop: "src",
  editor: "../../packages/island-editor/src",
  gamepad: "../../packages/virtual-gamepad/src",
};
type Owner = keyof typeof SOURCES;
const OWNERS = Object.keys(SOURCES) as Owner[];

const read = (owner: Owner, kind: RegExp) =>
  readdirSync(SOURCES[owner], { recursive: true, encoding: "utf8" })
    .filter((file) => kind.test(file) && !/\.test\.|^test\W/.test(file))
    .map((file) => `${SOURCES[owner]}/${file}`)
    .map((file) => ({ file, text: readFileSync(file, "utf8") }));

interface Rule {
  readonly owner: Owner;
  readonly selector: string;
  readonly style: CSSStyleDeclaration;
}
/** 交给 jsdom 解析。媒体查询、嵌套和关键帧里的也都列出来，并列的选择器拆成一条一条。 */
const rules = OWNERS.flatMap((owner) =>
  read(owner, /\.css$/).flatMap(({ text }) => {
    const element = document.createElement("style");
    element.textContent = text;
    document.head.append(element);
    const list = (found: CSSRuleList): Rule[] =>
      [...found].flatMap((rule) => {
        const { selectorText, keyText, style, cssRules } = rule as CSSStyleRule & CSSKeyframeRule;
        const selectors: string[] = selectorText?.split(/,(?![^(]*\))/) ?? (keyText ? [keyText] : []);
        return [...selectors.map((one) => ({ owner, selector: one.trim(), style })), ...(cssRules ? list(cssRules) : [])];
      });
    return list(element.sheet!.cssRules);
  }),
);
/** 最后落在这个类名上的规则，给一项样式写过的所有值。 */
function values(name: string, ...properties: string[]): string[] {
  const subject = new RegExp(`\\.${name}(?![\\w-])[^\\s>+~]*$`);
  return rules
    .filter(({ selector }) => subject.test(selector))
    .flatMap(({ style }) => properties.map((property) => style.getPropertyValue(property)))
    .filter((value) => value !== "");
}

type Theme = Readonly<Record<string, string>>;
const colors = (root: string): Theme =>
  Object.fromEntries(
    rules
      .filter(({ owner, selector }) => owner === "desktop" && selector === root)
      .flatMap(({ style }) => [...style].map((name) => [name.replace("--pl-", ""), style.getPropertyValue(name)])),
  );
const day = colors(":root");
const night = { ...day, ...colors(':root[data-theme="dark"]') };

const channels = (color: string) =>
  color.startsWith("#") ? [1, 3, 5].map((i) => parseInt(color.slice(i, i + 2), 16)) : color.match(/\d+/g)!.map(Number);
const luminance = (color: string) =>
  channels(color)
    .map((value) => value / 255)
    .map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4))
    .reduce((sum, c, i) => sum + c * [0.2126, 0.7152, 0.0722][i]!, 0);
function contrast(a: string, b: string): number {
  const [low, high] = [luminance(a), luminance(b)].sort((x, y) => x - y) as [number, number];
  return (high + 0.05) / (low + 0.05);
}
/** 一项样式在这套主题里是什么颜色，不是纯色就没有。组件包把 `--pl-blue` 记作 `--_blue`，个别变量就写在同一条规则里。 */
function colorOf(value: string, theme: Theme, style?: CSSStyleDeclaration): string | undefined {
  const name = /^var\(--([\w-]+)/.exec(value)?.[1];
  if (!name) return /^(#|rgb\(\d)/.test(value) ? value : undefined;
  const local = style?.getPropertyValue(`--${name}`);
  return local ? colorOf(local, theme, style) : theme[name.replace(/^(_|pl-)/, "")];
}

describe.each([
  ["白天", day],
  ["夜晚", night],
])("%s主题", (_, theme) => {
  const backgrounds = ["bg", "surface", "surface-2"];
  it.each(["text", "muted", "accent", "plan", "ok"].flatMap((f) => backgrounds.map((b) => [f, b])))(
    "%s 在 %s 上达到正文 AA",
    (fore, back) => expect(contrast(theme[fore!]!, theme[back!]!)).toBeGreaterThanOrEqual(4.5),
  );
  it.each(backgrounds)("danger 标记在 %s 上达到图形 AA", (back) =>
    expect(contrast(theme.danger!, theme[back]!)).toBeGreaterThanOrEqual(3),
  );
  it.each([
    ["on-blue", "blue"],
    ["on-spot", "lilac"],
    ["on-spot", "mint"],
    ["on-spot", "yellow"],
    ["on-spot", "edge"],
    // 直接印在画面上的字，靠外面的一圈白衬出来。
    ["print", "halo"],
  ])("印在票面上的 %s，在 %s 上达到正文 AA", (ink, face) =>
    expect(contrast(theme[ink]!, theme[face]!)).toBeGreaterThanOrEqual(4.5),
  );
  it("急停按钮上的文字达到 AA", () => {
    const [ink, face] = [values("pl-app-estop", "color")[0]!, values("pl-app-estop-face", "fill")[0]!];
    expect(contrast(colorOf(ink, theme)!, colorOf(face, theme)!)).toBeGreaterThanOrEqual(4.5);
  });
  // 颜色本身够清楚，用的时候也不能配错，例如把白字印在薄荷绿上。
  it("同一处既定了底色又定了字色的，都达到正文 AA", () => {
    const pairs = rules.flatMap(({ selector, style }) => {
      const first = (...names: string[]) => names.map((name) => style.getPropertyValue(name)).find((value) => value !== "") ?? "";
      // 底色叠了几层时，最后写的那层铺在最下面。
      const face = first("--tone", "--_face", "background", "background-color").split(/,(?![^(]*\))/).at(-1)!.trim();
      const [back, ink] = [colorOf(face, theme, style), colorOf(first("--on-tone", "color"), theme, style)];
      return back && ink ? [{ selector, ratio: contrast(ink, back) }] : [];
    });
    expect(pairs.length).toBeGreaterThan(20);
    expect(pairs.filter(({ ratio }) => ratio < 4.5)).toEqual([]);
  });
});

it("印在海面上的岛名和界面用同一种墨", () => {
  const light = readFileSync(`${SOURCES.editor}/render/world/light.ts`, "utf8");
  expect(/const INKS = \[(.*?)\]/.exec(light)![1]!.match(/#\w{6}/g)).toEqual([day.print, night.print]);
});

// 浏览器里看不出来，桌面软件里这样的图片一张也不显示。
it("样式里没有内容安全策略不允许的 data: 图片", () => {
  const { csp } = JSON.parse(readFileSync("src-tauri/tauri.conf.json", "utf8")).app.security;
  expect(csp["img-src"]).not.toContain("data:");
  for (const owner of OWNERS) {
    const files = read(owner, /\.css$/);
    expect(files, owner).not.toEqual([]);
    expect(files.filter(({ text }) => /url\(\s*["']?data:/.test(text)).map(({ file }) => file)).toEqual([]);
  }
});

it("danger 和急停的红不用作文字颜色", () => {
  const red = rules.filter(({ style }) => /^var\(--(pl-|_)(danger|stop)\b/.test(style.getPropertyValue("color")));
  expect(red.map(({ selector }) => selector)).toEqual([]);
});

describe("层级", () => {
  /** 只该写一处。写了两处，就分不清哪一处算数。 */
  const layerOf = (name: string) => {
    const found = values(name, "z-index");
    expect(found, name).toHaveLength(1);
    return Number(found[0]);
  };

  it("急停和手柄在所有东西之上，互换的动画里也一样", () => {
    const hand = layerOf("pl-app-hand");
    const written = rules.map(({ selector, style }) => ({ at: selector, z: style.getPropertyValue("z-index") }));
    const moving = OWNERS.flatMap((owner) => read(owner, /\.tsx?$/)).flatMap(({ file, text }) =>
      [...text.matchAll(/\bzIndex\b\W*(\w*)/g)].map(([, z]) => ({ at: file, z: z! })),
    );
    expect(moving).not.toEqual([]);
    const others = [...written, ...moving].filter(({ at, z }) => z !== "" && at !== ".pl-app-hand");
    expect(others.filter(({ z }) => !(Number(z) < hand))).toEqual([]);
  });
  it("急停的结果写在字条里，字条在询问没保存改动的遮罩之上", () => {
    render(createElement(Slips, { gamepad: new GamepadSession(new DeviceController()), syncUncertain: false }));
    expect(document.querySelector(".pl-app-stop-result")!.closest(".pl-app-slips")).not.toBeNull();
    expect(layerOf("pl-app-slips")).toBeGreaterThan(layerOf("pl-app-overlay"));
    // 遮罩自己要盖得住桌面上的东西。
    for (const name of ["desk", "letter"]) expect(layerOf(`pl-app-${name}`)).toBeLessThan(layerOf("pl-app-overlay"));
  });
});

it("字条有没有、有几张，都不会挤动画面、票签和急停", () => {
  for (const name of ["slips", "hand", "desktop", "stage", "desk", "letter", "overlay"]) {
    expect(values(`pl-app-${name}`, "position"), name).toEqual(["absolute"]);
  }
  expect(values("pl-app-stage", "inset")).toEqual(["0px"]);
});

// 按着一个键的时候按钮要是缩小了，紧接着点在边上的左键就会落在外面。
it("按下急停时，能点的范围不变", () => {
  const own = rules.filter(({ selector }) => /\.pl-app-estop(::?[\w-]+(\([^)]*\))?)*$/.test(selector));
  expect(own.length).toBeGreaterThan(3);
  for (const { selector, style } of own) {
    const moved = ["scale", "transform", "translate", "rotate", "zoom"].filter((name) => style.getPropertyValue(name) !== "");
    expect(moved, selector).toEqual([]);
  }
});

// 系统要求减少动态效果时，信纸和纸片上的动画都关掉。这一圈说的是按了多久，不能一起关掉。
it("减少动态效果时，按住 Esc 的黄圈改成一格一格地走", () => {
  const css = readFileSync("src/desk/desk.css", "utf8");
  const calm = /@media \(prefers-reduced-motion: reduce\) \{\s*\.pl-app-estop\[data-holding\] \.pl-app-estop-hold \{([^}]*)\}/.exec(css);
  expect(calm?.[1]).toMatch(/animation: pl-app-hold 1s steps\(\d+, end\) forwards !important;/);
});

// 字条排成一列占着一块地方，没有字的部分不能挡着下面。
it("字条之外的空白不挡鼠标，字条自己可以点", () => {
  expect(values("pl-app-slips", "pointer-events")).toEqual(["none"]);
  expect(values("pl-app-slip", "pointer-events")).toEqual(["auto"]);
});

// hidden 挡得住滚轮，挡不住焦点：收到窗口外的小图拿到焦点时，浏览器会把整个窗口滚过去。
it.each(["pl-app", "pl-app-stage"])("%s 伸到窗口外面的部分只裁掉，不能滚过去看", (name) => {
  expect(values(name, "overflow", "overflow-x", "overflow-y")).toEqual(["clip"]);
});

// 模态对话框会让其余部分都不能点，急停也在内；浮在浏览器最上层的东西，层级再高也压不过。
it("不使用模态对话框，也不使用浏览器的最上层", () => {
  const code = [
    ...["index.html", "pad.html"].map((file) => ({ file, text: readFileSync(file, "utf8") })),
    ...OWNERS.flatMap((owner) => read(owner, /\.tsx?$/)),
  ];
  const banned = [
    /<dialog\b|createElement\(\s*["']dialog["']|\bshowModal\b|aria-modal/,
    /(?<![\w$.])(?:(?:window|globalThis|self)\.)?(?:alert|confirm|prompt)\(/,
    /\bpopover\b|\bshowPopover\b|\brequestFullscreen\b/,
  ];
  const found = code.flatMap(({ file, text }) => {
    const spoken = text.replace(/\/\*[^]*?\*\/|(?<!:)\/\/.*/g, "");
    return banned.flatMap((pattern) => pattern.exec(spoken)?.[0] ?? []).map((what) => `${file}: ${what}`);
  });
  expect(found).toEqual([]);
});

/*
 * 三处样式在同一张页面上，同名的类会互相改样子。这里比的是类名：
 * 一边的元素用到的名字，不能在另一边的样式里另有含义；要改别人的样子，得写明是自己的哪个部件里的。
 * 按元素名写的规则（如 `.pl-app kbd`）和变量不在其内。
 */
describe("类名", () => {
  const names = (text: string) => [...new Set(text.match(/(?<![\w-])pl-[a-z][\w-]*/g))].sort();
  const styled = (owner: Owner) => names(rules.filter((rule) => rule.owner === owner).map((rule) => rule.selector).join("\n"));
  const used = (owner: Owner) => names(read(owner, /\.tsx?$/).map(({ text }) => text).join("\n"));
  const mine = (name: string) => /^pl-app(-|$)/.test(name);

  it("编辑器和手柄只共用一种按钮，其余的名字互不相同", () => {
    const [editor, gamepad] = (["editor", "gamepad"] as const).map((owner) => new Set([...styled(owner), ...used(owner)]));
    expect([...gamepad!].filter((name) => editor!.has(name))).toEqual(["pl-button"]);
  });
  it("桌面端自己的名字都以 pl-app 开头，组件包不用这样的名字；其余的名字，组件包里都有", () => {
    expect([...styled("editor"), ...used("editor"), ...styled("gamepad"), ...used("gamepad")].filter(mine)).toEqual([]);
    const theirs = new Set([...styled("editor"), ...styled("gamepad")]);
    expect([...styled("desktop"), ...used("desktop")].filter((name) => !mine(name) && !theirs.has(name))).toEqual([]);
  });
  it("桌面端改纸品的样子，只改自己部件里的，不碰编辑器里面的", () => {
    // 编辑器就在这几层里面，只写它们等于没有限定。
    const around = /^pl-app(-desktop|-stage|-card|-card-picture|-island)?$/;
    const loose = rules.filter(({ owner, selector }) => {
      const [own, others] = [names(selector).filter(mine), names(selector).filter((name) => !mine(name))];
      return owner === "desktop" && others.length > 0 && own.every((name) => around.test(name));
    });
    expect(loose.map(({ selector }) => selector)).toEqual([]);
  });
  // 引用了没有定义的变量，整条样式都不生效，色块就成了透明的。
  it("用到的变量都有定义，或者写了备用值", () => {
    const sheets = OWNERS.flatMap((owner) => read(owner, /\.css$/)).map(({ text }) => text).join("\n");
    const scripts = OWNERS.flatMap((owner) => read(owner, /\.tsx?$/)).map(({ text }) => text).join("\n");
    const defined = new Set([...(sheets.match(/--[\w-]+(?=\s*:)/g) ?? []), ...(scripts.match(/(?<=")--[\w-]+(?=")/g) ?? [])]);
    const needed = new Set(sheets.match(/(?<=var\(\s*)--[\w-]+(?=\s*\))/g));
    expect(needed.size).toBeGreaterThan(20);
    expect([...needed].filter((name) => !defined.has(name))).toEqual([]);
  });
  // 关键帧的名字全页共用，重名时只剩最后加载的一份。
  it("动画的名字不重复", () => {
    const all = OWNERS.flatMap((owner) => read(owner, /\.css$/)).flatMap(({ text }) => text.match(/(?<=@keyframes\s+)[\w-]+/g) ?? []);
    expect(all).not.toEqual([]);
    expect(all.filter((name, i) => all.indexOf(name) !== i)).toEqual([]);
  });
});

it("岛的画布单独合成，上面贴着活的游戏画面时不会缺一块", () => {
  // 浏览器略过被小图挡住的部分时，会把画布的上下弄反，在另一头露出底色。jsdom 画不出来，只能守住这条样式。
  expect(values("pl-island-canvas", "filter")).toEqual(["opacity(1)"]);
});
