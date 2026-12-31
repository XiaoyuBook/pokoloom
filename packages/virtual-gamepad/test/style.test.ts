import { readFileSync } from "node:fs";
import { expect, it } from "vitest";

const css = readFileSync(new URL("../src/style.css", import.meta.url), "utf8").replace(/\/\*[^]*?\*\//g, "");
const selectors = [...css.matchAll(/([^{}]*)\{/g)].map(([, selector]) => selector!.trim());

// 主窗口里还有 island-editor 和宿主自己的样式，类名相同就会互相改样子。
it("只用本包自己的类名，通用的按钮样式只在键位图里生效", () => {
  const own = /^\.pl-(pad|map|bind|mouse|key-face|key-letter)(-|$)/;
  const names = new Set(selectors.flatMap((selector) => selector.match(/\.[a-z][\w-]*/g) ?? []));
  expect([...names].filter((name) => !own.test(name))).toEqual([".pl-button"]);
  for (const selector of selectors) {
    if (selector.includes(".pl-button")) expect(selector).toMatch(/^\.pl-map/);
  }
});

// 宿主写过 `.pl-app kbd`，又在本包之后加载。只带一个类名的规则压不过它，标签会多出一圈边，还会挪开位置。
it("键位图里的标签和表单控件，不会被宿主按元素名写的规则盖住", () => {
  const controls = selectors
    .flatMap((selector) => selector.split(/,(?![^(]*\))/))
    .map((selector) => selector.trim())
    .filter((selector) => /[\s>(](kbd|button|select|input)\b/.test(selector) && !/^(:where|\.pl-pad)\b/.test(selector));
  expect(controls).not.toEqual([]);
  expect(controls.filter((selector) => !/^\.pl-map\s/.test(selector))).toEqual([]);
});

// 键的颜色由票面的蓝调出来，两种主题的蓝不同，只调一种会顾不上另一种。
it.each([
  ["白天", "#1a1d85"],
  ["夜晚", "#2a2fb4"],
])("%s：键上的白字对比度至少 4.5，没有字的键和底座至少 3", (_, blue) => {
  const mix = (name: string) => {
    const [, share, other] = new RegExp(`--_${name}: color-mix\\(in srgb, var\\(--_blue\\) (\\d+)%, (#\\w{6})\\)`).exec(css)!;
    return channels(blue).map((value, i) => value + (channels(other!)[i]! - value) * (1 - Number(share) / 100));
  };
  expect(contrast(channels("#ffffff"), mix("key"))).toBeGreaterThanOrEqual(4.5);
  expect(contrast(mix("key"), mix("well"))).toBeGreaterThanOrEqual(3);
});

// 桌面软件的内容安全策略不允许，浏览器里却看不出来。
it("不引用任何图片、字体和别的样式文件", () => {
  expect(css).not.toMatch(/url\(|@import|@font-face/);
});

/** 红、绿、蓝，0 到 1。 */
function channels(hex: string): number[] {
  return [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16) / 255);
}

/** 浅的比深的亮多少倍。 */
function contrast(light: number[], dark: number[]): number {
  const [bright, dim] = [light, dark].map((color) => {
    const [r, g, b] = color.map((value) => (value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r! + 0.7152 * g! + 0.0722 * b! + 0.05;
  });
  return bright! / dim!;
}
