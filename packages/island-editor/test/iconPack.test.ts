import * as fc from "fast-check";
import { describe, expect, it } from "vitest";
import { type IconPackManifest, PackError, parsePack, readPack, safePath } from "../src/core";
import { ICON_MANIFEST } from "./icons";

function icons(change: object = {}): IconPackManifest {
  const pack = parsePack(JSON.stringify({ ...ICON_MANIFEST, ...change }));
  if (pack.kind !== "icons") throw new Error("应认作图标包");
  return pack.manifest;
}

describe("图标资源包清单", () => {
  it("按内容认出两种素材包", () => {
    expect(icons().name).toBe("测试图标");
    const looks = {
      format: "pokoloom-asset-pack",
      format_version: "0.1",
      name: "贴图",
      assets: {},
    };
    expect(parsePack(JSON.stringify(looks)).kind).toBe("looks");
    // 已有格式不受旁边多出来的字段影响。
    expect(parsePack(JSON.stringify({ ...ICON_MANIFEST, ...looks })).kind).toBe("looks");
  });

  it.each([{}, [], null, 1, { schema_version: "resourcepack/0.2", name: "x" }, { name: "x" }])(
    "不认识的清单说明需要什么：%j",
    (raw) => expect(() => parsePack(JSON.stringify(raw))).toThrow(/resourcepack\/0\.1/),
  );

  it("文件夹里没有清单时说明原因", async () => {
    await expect(readPack({ read: async () => null })).rejects.toThrow("pack.json");
  });

  it("按模板补零，已经够长时不截断", () => {
    expect(icons().iconPath("test:item/7")).toBe("icons/item_0007.png");
    expect(icons().iconPath("test:item/12345")).toBe("icons/item_12345.png");
    expect(icons({ icon_path_template: "{id}.PNG" }).iconPath("test:item/7")).toBe("7.PNG");
    const padded = icons({ asset_key_pattern: "test:{id:03d}/icon" });
    expect(padded.iconPath("test:007/icon")).toBe("icons/item_0007.png");
    expect(padded.iconPath("test:7/icon")).toBeNull();
  });

  it.each([
    "test:item/",
    "test:item/x",
    "test:item/07",
    "test:item/-1",
    "test:item/1e3",
    "test:item/1/../2",
    "test:item/١",
    "test:item/1234567890",
    "other:item/1",
    "xtest:item/1",
  ])("不属于素材包的标识没有图标：%s", (key) => expect(icons().iconPath(key)).toBeNull());

  it.each([
    "icons/{name}.png",
    "icons/{id}_{id}.png",
    "icons/{id:4d}.png",
    "icons/{id:0d}.png",
    "icons/{id:04x}.png",
    "icons/{id:004d}.png",
    "icons/{id:012d}.png",
    "icons/{id!r}.png",
    "icons/{{id}}.png",
    "icons/{ id }.png",
    "icons/{}.png",
    "icons/item.png",
    `${"a".repeat(300)}{id}.png`,
    null,
    7,
  ])("拒绝不支持的模板 %j", (template) => {
    expect(() => icons({ icon_path_template: template })).toThrow(PackError);
    expect(() => icons({ asset_key_pattern: template })).toThrow(PackError);
  });

  it.each([
    "../{id}.png",
    "icons/../../{id}.png",
    "/etc/{id}.png",
    "C:/{id}.png",
    "C:{id}.png",
    "\\\\host\\{id}.png",
    "icons\\{id}.png",
    "https://example.test/{id}.png",
    "//example.test/{id}.png",
    "./{id}.png",
    "icons//{id}.png",
    "%2e%2e/{id}.png",
    "icons/%4{id}.png",
    "icons/%{id}.png",
    "icons/{id}.png?x",
    "icons/{id}.png#x",
    "icons/\u0000{id}.png",
    "icons/{id}.svg",
    "icons/{id}.png.exe",
    "icons/{id}",
  ])("拒绝越界或类型不对的路径 %j", (template) =>
    expect(() => icons({ icon_path_template: template })).toThrow(PackError),
  );

  it("任何模板和标识得到的路径都在包内，且不同标识不会指向同一个文件", async () => {
    const piece = fc.constantFrom(
      "a",
      "icons",
      "/",
      "..",
      ".",
      "%2e",
      "\\",
      ":",
      "{",
      "}",
      " ",
      "é",
    );
    const text = fc.array(piece, { maxLength: 5 }).map((p) => p.join(""));
    const hole = fc.constantFrom("{id}", "{id:02d}", "{id:04d}", "{id:9d}", "{id", "");
    await fc.assert(
      fc.property(
        text,
        hole,
        text,
        fc.uniqueArray(fc.nat(99_999), { minLength: 2 }),
        (a, h, b, ids) => {
          let pack: IconPackManifest;
          try {
            pack = icons({ icon_path_template: `${a}${h}${b}.png` });
          } catch (error) {
            expect(error).toBeInstanceOf(PackError);
            return;
          }
          const paths = ids.map((id) => pack.iconPath(`test:item/${id}`)!);
          for (const path of paths) {
            expect(safePath(path)).toBe(path);
            expect(path).toMatch(/\.png$/);
            expect(new URL(path, "http://pack.test/root/").href).toContain(
              "http://pack.test/root/",
            );
          }
          expect(new Set(paths).size).toBe(ids.length);
        },
      ),
      { numRuns: 2000 },
    );
  });
});
