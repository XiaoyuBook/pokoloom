import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const css = readFileSync("src/styles.css", "utf8");
function colors(selector: string): Record<string, string> {
  const block = css.split(`${selector} {`)[1]!.split("}")[0]!;
  return Object.fromEntries([...block.matchAll(/--pl-([\w-]+): (#\w{6})/g)].map((m) => [m[1], m[2]]));
}
const luminance = (hex: string) =>
  [1, 3, 5]
    .map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
    .map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4))
    .reduce((sum, c, i) => sum + c * [0.2126, 0.7152, 0.0722][i]!, 0);
function contrast(a: string, b: string): number {
  const [low, high] = [luminance(a), luminance(b)].sort((x, y) => x - y) as [number, number];
  return (high + 0.05) / (low + 0.05);
}

describe.each([
  ["深色", ":root"],
  ["浅色", ':root[data-theme="light"]'],
])("%s主题", (_, selector) => {
  const theme = colors(selector);
  const backgrounds = ["bg", "surface", "surface-2"];
  it.each(["text", "muted", "accent", "plan", "ok"].flatMap((f) => backgrounds.map((b) => [f, b])))(
    "%s 在 %s 上达到正文 AA",
    (fore, back) => expect(contrast(theme[fore!]!, theme[back!]!)).toBeGreaterThanOrEqual(4.5),
  );
  it.each(backgrounds)("danger 标记在 %s 上达到图形 AA", (back) =>
    expect(contrast(theme.danger!, theme[back]!)).toBeGreaterThanOrEqual(3),
  );
  it("急停按钮上的文字达到 AA", () => expect(contrast(theme.bg!, theme.danger!)).toBeGreaterThanOrEqual(4.5));
});

// 浏览器里看不出来，桌面软件里这样的图片一张也不显示。
it("样式里没有内容安全策略不允许的 data: 图片", () => {
  const { csp } = JSON.parse(readFileSync("src-tauri/tauri.conf.json", "utf8")).app.security;
  expect(csp["img-src"]).not.toContain("data:");
  const packages = ["island-editor", "virtual-gamepad"].map((name) => `../../packages/${name}/src/style.css`);
  for (const file of ["src/styles.css", ...packages]) {
    expect(readFileSync(file, "utf8")).not.toMatch(/url\(\s*["']?data:/);
  }
});

it("danger 不用作文字颜色", () => {
  expect(css).not.toMatch(/(?<![\w-])color:\s*var\(--pl-danger\)/);
});

it("急停结果横跨网格并位于遮罩之上", () => {
  const block = css.split(".pl-app-stop-result {")[1]!.split("}")[0]!;
  expect(block).toContain("grid-column: 1 / -1");
  expect(block).toContain("grid-row: 2");
  expect(Number(block.match(/z-index:\s*(\d+)/)![1])).toBeGreaterThan(20);
});

it("急停横幅为空时，桌面端与窄屏主区仍固定落在 1fr 剩余行", () => {
  const [desktopCss, mobileCss] = css.split("@media (max-width: 760px) {");
  expect(desktopCss!.split(".pl-app-nav {")[1]!.split("}")[0]).toContain("grid-row: 3");
  expect(desktopCss!.split(".pl-app-main {")[1]!.split("}")[0]).toContain("grid-row: 3");
  expect(mobileCss!.split(".pl-app-nav {")[1]!.split("}")[0]).toContain("grid-row: 3");
  expect(mobileCss!.split(".pl-app-main {")[1]!.split("}")[0]).toContain("grid-row: 4");
});
