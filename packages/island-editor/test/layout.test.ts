// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it } from "vitest";
import { insetsOf } from "../src/ui/layout";

afterEach(() => document.body.replaceChildren());

/** 造一个面板。jsdom 不排版，位置和大小都由这里给。 */
function box(parent: HTMLElement, [left, top, width, height]: number[], data: Record<string, string> = {}): HTMLElement {
  const element = parent.appendChild(document.createElement("div"));
  Object.assign(element.dataset, data);
  const sizes = { offsetLeft: left, offsetTop: top, offsetWidth: width, offsetHeight: height, offsetParent: parent };
  for (const [name, value] of Object.entries(sizes)) Object.defineProperty(element, name, { value });
  return element;
}

describe("面板遮住了画面多少", () => {
  it("四边各按最靠里的那块算；暂时收起来的、没有大小的不算", () => {
    const frame = box(document.body, [40, 30, 1280, 800]);
    expect(insetsOf(frame)).toEqual({ left: 0, right: 0, top: 0, bottom: 0 });
    box(frame, [16, 160, 240, 400], { edge: "left" });
    box(frame, [16, 160, 200, 400], { edge: "left" });
    box(frame, [16, 160, 900, 400], { edge: "left", away: "" });
    box(box(frame, [0, 0, 900, 400], { away: "" }), [0, 0, 800, 90], { edge: "top" });
    box(frame, [0, 700, 0, 0], { edge: "bottom" });
    box(frame, [300, 690, 500, 94], { edge: "bottom" });
    box(frame, [0, 0, 1280, 20], { edge: "top" });
    expect(insetsOf(frame)).toEqual({ left: 256, right: 0, top: 20, bottom: 110 });
  });

  it("面板套在别的盒子里时，一层层加起来，不把里层的位置当成离画面的距离", () => {
    const frame = box(document.body, [0, 0, 1280, 800]);
    const column = box(frame, [1100, 220, 164, 480]);
    box(column, [84, 0, 80, 300], { edge: "right" });
    expect(insetsOf(frame).right).toBe(1280 - 1184);
  });
});

describe("样式", () => {
  const css = readFileSync("src/style.css", "utf8");
  const rule = (selector: string) => css.split(`\n${selector} {`)[1]!.split("}")[0]!;

  // 焦点落到画面外的按钮上时，浏览器会把 overflow: hidden 的盒子滚过去，整个界面就错位了。
  it("铺满的画面裁掉多余的部分，但不能被滚动", () => {
    expect(rule(".pl-island-frame")).toMatch(/overflow: clip;/);
  });

  it("在地块里，左上角的字停在宿主占着的右上角左边，不伸到它底下", () => {
    expect(rule(".pl-where[data-inside]")).toMatch(/max-width: calc\(100% - [^;]*var\(--pl-keep-corner, 0px\)[^;]*\);/);
  });
});
