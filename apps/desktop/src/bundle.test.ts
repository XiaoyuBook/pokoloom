// @vitest-environment node
import { build } from "vite";
import type { Rolldown } from "vite";
import { beforeAll, describe, expect, it } from "vitest";

/** 真的打包一次。开发时样式按引入的先后生效，打包时会拆成几份，先后可能不一样。 */
const files = new Map<string, string>();
beforeAll(async () => {
  const { output } = (await build({ logLevel: "silent", build: { write: false } })) as Rolldown.RolldownOutput;
  for (const file of output) files.set(file.fileName, String(file.type === "chunk" ? file.code : file.source));
}, 60_000);

describe("打包出来的页面", () => {
  it.each([
    ["index.html", "主窗口", 100],
    ["pad.html", "悬浮窗", 10],
  ])("%s（%s）里，桌面自己的样式都在组件包的后面，盖得过它们", (page, _, least) => {
    const links = [...files.get(page)!.matchAll(/<link rel="stylesheet"[^>]* href="\/([^"]+)"/g)];
    const css = links.map(([, file]) => files.get(file!)!).join("");
    // 单独一个类名的规则，组件包才有；桌面自己的都以 pl-app 开头。
    const theirs = [...css.matchAll(/(?<=^|[{}])\.pl-(?!app\b)[\w-]+(?=\{)/g)];
    expect(theirs.length).toBeGreaterThan(least);
    const own = css.indexOf(".pl-app");
    expect(own).toBeGreaterThan(0);
    expect(theirs.filter(({ index }) => index > own).map(([name]) => name)).toEqual([]);
  });
});
