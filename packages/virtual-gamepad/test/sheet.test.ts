import { expect, it } from "vitest";
import { PAD_SIZES, type PadSize } from "../src/settings.ts";
import { SHEETS } from "../src/sheet.ts";

it.each(Object.keys(PAD_SIZES) as PadSize[])("%s 号悬浮窗：每一块都在窗口里，急停不小于 24 见方", (size) => {
  const { width, height, shoulders, halves, foot, stop } = SHEETS[size];
  expect([width, height]).toEqual(PAD_SIZES[size]);
  const { left, right } = halves;
  for (const box of [...shoulders, left.face, left.rail, right.face, right.rail, foot, stop]) {
    const room = [box.x, box.y, width - box.x - box.width, height - box.y - box.height];
    expect(Math.min(...room)).toBeGreaterThanOrEqual(0);
  }
  expect(Math.min(stop.width, stop.height)).toBeGreaterThanOrEqual(24);
});
