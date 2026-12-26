import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { type Rolldown, build } from "vite";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";

/** 真的构建一次演示页，核对产物里有什么、没有什么。 */
describe("演示页的构建产物", () => {
  const MARK = "只在本机的物件";
  let root: string;
  let files: { name: string; text: string }[];

  beforeAll(async () => {
    root = mkdtempSync(join(tmpdir(), "pokoloom-local-"));
    mkdirSync(join(root, "local-assets/catalog"), { recursive: true });
    mkdirSync(join(root, "resourcepacks/mine"), { recursive: true });
    writeFileSync(join(root, "local-assets/catalog/catalog.json"), JSON.stringify({ name: MARK }));
    writeFileSync(join(root, "resourcepacks/mine/pack.json"), JSON.stringify({ name: MARK }));
    vi.stubEnv("POKOLOOM_LOCAL_ROOT", root);
    const result = (await build({
      mode: "demo",
      logLevel: "silent",
      build: { write: false },
    })) as Rolldown.RolldownOutput;
    files = result.output.map((file) => ({
      name: file.fileName,
      text: file.type === "chunk" ? file.code : Buffer.from(file.source).toString("utf8"),
    }));
  }, 60_000);
  afterAll(() => {
    vi.unstubAllEnvs();
    rmSync(root, { recursive: true, force: true });
  });

  // 样式曾经在构建时被当作没有用处而丢掉，页面只剩浏览器默认的按钮。
  it("带着编辑器的样式", () => {
    const css = files.filter((f) => f.name.endsWith(".css")).map((f) => f.text).join("");
    for (const name of [".pl-island-frame", ".pl-hotbar", ".pl-place", ".demo-bar"]) {
      expect(css).toContain(name);
    }
  });

  it("不带本机的目录、素材和路径", () => {
    for (const { name, text } of files) {
      expect(text.includes(MARK), name).toBe(false);
      expect(text.includes(root), name).toBe(false);
    }
  });
});
