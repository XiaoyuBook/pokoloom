import { expect, it } from "vitest";
import { limitContextMenu } from "./contextMenu";

const opens = (html: string): boolean => {
  document.body.innerHTML = html;
  const target = document.querySelector("[data-target]") ?? document.body.firstElementChild!;
  const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
  target.addEventListener("contextmenu", limitContextMenu);
  target.dispatchEvent(event);
  return !event.defaultPrevented;
};

it("只有能输入文字的地方才有右键菜单", () => {
  for (const type of ["text", "search", "number"]) expect(opens(`<input type="${type}">`), type).toBe(true);
  expect(opens("<input>")).toBe(true);
  expect(opens("<textarea></textarea>")).toBe(true);
  for (const type of ["checkbox", "radio", "range", "button", "color", "file"]) {
    expect(opens(`<input type="${type}">`), type).toBe(false);
  }
  for (const html of ["<button></button>", "<canvas></canvas>", "<p></p>", "<label><b data-target></b><input></label>"]) {
    expect(opens(html), html).toBe(false);
  }
});
