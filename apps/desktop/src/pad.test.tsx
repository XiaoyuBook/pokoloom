import { act, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { EASYCON_LOST, EASYCON_READY, FakeBackend, KEYS } from "./test/backend";
import { isolate } from "./test/desktop";

isolate();

it("悬浮窗真正的入口：说的是正连着的那种设备，断线后「按键还按着」的警告不会没有", async () => {
  // 主窗口后来换选了别的。
  localStorage.setItem("pokoloom.gamepad.device", "simulatedTwinjoy");
  document.body.innerHTML = '<div id="root"></div>';
  const backend = new FakeBackend("pad");
  backend.setGamepad(EASYCON_READY);
  backend.setPad(KEYS);
  await act(() => import("./pad"));
  await backend.push(EASYCON_LOST);
  expect(screen.getByRole("alert").textContent).toMatch(/按键很可能还按着/);
});
