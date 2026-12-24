import * as fc from "fast-check";
import { describe, expect, it } from "vitest";
import { PackError, parseManifest, readGlbJson, rewriteGltfUris, safePath } from "../src/core";
import { parseStrictJson } from "../src/core/strictJson";

const manifest = (assets: unknown) =>
  JSON.stringify({ format: "pokoloom-asset-pack", format_version: "0.1", name: "测试", assets });

const FORBIDDEN = [
  "http://example.test/a.png",
  "https://example.test/a.png",
  "HTTPS://example.test/a.png",
  "//example.test/a.png",
  "file:///etc/a.png",
  "data:image/svg+xml;base64,AAAA",
  "javascript:alert(1)",
  "blob:abc",
  "/etc/a.png",
  "C:/a.png",
  "C:\\a.png",
  "\\\\host\\a.png",
  "../a.png",
  "a/../../b.png",
  "a/..",
  "a/.. /b.png",
  "./a.png",
  "a//b.png",
  "..%2fa.png",
  "%2e%2e/a.png",
  "%252e%252e/a.png",
  "a%5c..%5cb.png",
  "%2Fetc/a.png",
  "a%00.png",
  "a.png?x=1",
  "a.png#x",
  "%zz.png",
  "",
];

describe("素材包路径", () => {
  it.each(FORBIDDEN)("清单和 glTF 都拒绝 %j", (path) => {
    expect(() => safePath(path)).toThrow(PackError);
    const { manifest: pack, issues } = parseManifest(manifest({ "a:b": { texture: path } }));
    expect(pack.assets.size).toBe(0);
    expect(issues).toHaveLength(1);
    const inside = [
      { buffers: [{ uri: path }] },
      { images: [{ uri: path }] },
      { extensions: { VENDOR_x: { nested: [{ uri: path }] } } },
    ];
    for (const gltf of inside) {
      expect(() => rewriteGltfUris(gltf, "models/a.gltf", (p) => p)).toThrow(PackError);
    }
  });

  it("通过检查的路径始终留在素材包内", async () => {
    const piece = fc.constantFrom(
      "..",
      ".",
      "/",
      "\\",
      "%2e",
      "%2f",
      "%25",
      ":",
      "a",
      "b.png",
      " ",
    );
    await fc.assert(
      fc.property(fc.array(piece, { maxLength: 8 }), (parts) => {
        let path: string;
        try {
          path = safePath(parts.join(""));
        } catch (error) {
          expect(error).toBeInstanceOf(PackError);
          return;
        }
        const url = new URL(path, "http://pack.test/root/");
        expect(url.origin).toBe("http://pack.test");
        expect(decodeURIComponent(url.pathname).startsWith("/root/")).toBe(true);
      }),
      { numRuns: 2000 },
    );
  });
});

describe("素材包清单", () => {
  it("属性：随机嵌套对象中的重复键和空键始终拒绝，空字符串值合法", async () => {
    const key = fc.constantFrom("a", "fills", "空间", "f.i-ls");
    await fc.assert(
      fc.asyncProperty(key, async (name) => {
        const escaped = [...name]
          .map((char) => "\\u" + char.charCodeAt(0).toString(16).padStart(4, "0"))
          .join("");
        const duplicate = `{"outer":[{"${name}":"","${escaped}":1}]}`;
        expect(() => parseStrictJson(duplicate, (message) => new PackError(message))).toThrow(
          /对象键重复/,
        );
        expect(parseStrictJson(`{"outer":[{"${name}":""}]}`, (message) => new PackError(message))).toEqual({
          outer: [{ [name]: "" }],
        });
      }),
    );
  });

  it("拒绝重复键、Unicode 转义重复键和空键，不静默丢项", () => {
    const duplicate = String.raw`{"format":"pokoloom-asset-pack","format_version":"0.1","name":"测试","assets":{"a:b":{"color":"#112233"},"a\u003ab":{"color":"#445566"}}}`;
    expect(() => parseManifest(duplicate)).toThrow(/对象键重复/);
    const empty = String.raw`{"format":"pokoloom-asset-pack","format_version":"0.1","name":"测试","assets":{"":{"color":"#112233"}}}`;
    expect(() => parseManifest(empty)).toThrow(/对象键不能为空/);
  });

  it("不能声明尺寸、占格等规则", () => {
    for (const field of ["dimensions", "footprint_cells", "rotation", "scale"]) {
      const { manifest: pack, issues } = parseManifest(
        manifest({ "a:b": { color: "#112233", [field]: 2 }, "a:c": { color: "#445566" } }),
      );
      expect([...pack.assets.keys()]).toEqual(["a:c"]);
      expect(issues[0]?.message).toContain(field);
    }
  });
  it("整体格式不对时拒绝整个包", () => {
    for (const source of ["", "[]", "{}", '{"format":"x"}']) {
      expect(() => parseManifest(source)).toThrow(PackError);
    }
  });
});

describe("glTF 引用", () => {
  it("相对路径以模型目录为基准，内嵌数据不变", () => {
    const data = "data:application/octet-stream;base64,AAAA";
    expect(
      rewriteGltfUris(
        { buffers: [{ uri: "x.bin" }, { uri: data }], images: [{ bufferView: 0 }] },
        "models/lamp/a.gltf",
        (p) => `<${p}>`,
      ),
    ).toEqual({
      buffers: [{ uri: "<models/lamp/x.bin>" }, { uri: data }],
      images: [{ bufferView: 0 }],
    });
  });
  it("损坏的 GLB 给出错误，不越界读取", async () => {
    await fc.assert(
      fc.property(fc.uint8Array({ maxLength: 64 }), (bytes) => {
        const glb = new Uint8Array(bytes);
        glb.set([0x67, 0x6c, 0x54, 0x46].slice(0, glb.length));
        expect(() => readGlbJson(glb.buffer)).toThrow(PackError);
      }),
    );
  });
});
