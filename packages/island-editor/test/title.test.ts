import { describe, expect, it } from "vitest";
import { layoutTitle } from "../src/render/Title";

/** 汉字和表情一格宽，其余半格多一点。 */
const measure = (text: string, size: number) =>
  [...text].reduce((sum, char) => sum + (/[\p{Script=Han}\p{Extended_Pictographic}]/u.test(char) ? 1 : 0.55), 0) * size;

const NAMES = [
  "岛",
  "晨风村",
  "很高的岛",
  "一二三四五六七",
  "一二三四五六七八九十",
  "Plan 1",
  "My very long and rather descriptive island name for testing",
  "without_any_spaces_but_quite_a_few_underscores_to_break_at",
  "Donaudampfschifffahrtsgesellschaftskapitänsmütze",
  "🏝️🌊🏡🌳🌻🏝️🌊🏡🌳🌻🏝️🌊🏡🌳🌻🏝️🌊🏡🌳🌻",
  "👨‍👩‍👧‍👦👨‍👩‍👧‍👦👨‍👩‍👧‍👦👨‍👩‍👧‍👦👨‍👩‍👧‍👦👨‍👩‍👧‍👦👨‍👩‍👧‍👦👨‍👩‍👧‍👦",
];
const WINDOWS = [420, 480, 600, 720, 860, 1024, 1280, 1920, 3840].flatMap((width) =>
  [520, 640, 800, 1080, 2160].map((height) => ({ width, height })),
);
const cases = NAMES.flatMap((name) => WINDOWS.map((window) => ({ name, window, ...layoutTitle(name, window, measure) })));

describe("印在海面上的岛名", () => {
  // 右上角是小图的位置，旁边还要写说明。
  it("再长的名字、再窄的窗口，也只占左边一小块", () => {
    const wide = cases.filter(({ window, width, marks }) => {
      const right = Math.max(...marks.map(({ text, x, size }) => x + measure(text, size)));
      return right > width + 0.01 || width > window.width * 0.36;
    });
    expect(wide.map(({ name, window, width }) => `${name}：${window.width}×${window.height} 里宽 ${Math.round(width)}`)).toEqual([]);
  });

  it("字不小于 20 像素，也不超过两行", () => {
    for (const { name, window, marks } of cases) {
      expect(Math.min(...marks.map(({ size }) => size)), `${name} ${window.width}`).toBeGreaterThanOrEqual(20);
      if (!/^\p{Script=Han}{2,7}$/u.test(name)) expect(marks.length, name).toBeLessThanOrEqual(2);
    }
  });

  it("写得下就写全；写不下时用省略号收尾，不把一个字或表情切成两半", () => {
    const whole = (text: string) => [...new Intl.Segmenter().segment(text)].map(({ segment }) => segment);
    for (const { name, marks } of cases) {
      const shown = marks.map(({ text }) => text).join("");
      const plain = (text: string) => text.replaceAll(/\s/g, "");
      if (!shown.endsWith("…")) {
        expect(plain(shown)).toBe(plain(name));
        continue;
      }
      const letters = whole(plain(shown).slice(0, -1));
      expect(letters.length).toBeGreaterThan(0);
      expect(letters).toEqual(whole(plain(name)).slice(0, letters.length));
    }
    const ends = (width: number, height: number) => layoutTitle(NAMES[6]!, { width, height }, measure).marks.at(-1)!.text;
    expect([ends(600, 520), ends(3840, 2160)]).toEqual([expect.stringMatching(/…$/), expect.stringMatching(/…$/)]);
  });
});
