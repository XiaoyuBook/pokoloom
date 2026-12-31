import { act, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { FakeBackend } from "./test/backend";
import { isolate, openLetter } from "./test/desktop";

isolate();

it("主窗口真正的入口：右键菜单一律拦住，设备信纸上能选设备", async () => {
  document.body.innerHTML = '<div id="root"></div>';
  new FakeBackend();
  await act(() => import("./main"));
  // 右键菜单里的「打印」会弹出模态框，挡住急停。
  const menu = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
  screen.getByRole("button", { name: /^急停/ }).dispatchEvent(menu);
  expect(menu.defaultPrevented).toBe(true);
  await openLetter("device");
  expect(screen.getByRole("group", { name: "设备类型" })).toBeTruthy();
});
