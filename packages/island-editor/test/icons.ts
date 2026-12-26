import { deflateSync } from "node:zlib";
import { type AssetPackSource, PACK_MANIFEST } from "../src/core";

/** 测试用的原创图标：全部由代码画出来，不使用任何现成图片。 */
export function png(width: number, height: number, rgba?: Uint8Array): Uint8Array<ArrayBuffer> {
  const rows = new Uint8Array(rgba ? height * (width * 4 + 1) : 0);
  for (let y = 0; rgba && y < height; y++) {
    rows.set(rgba.subarray(y * width * 4, (y + 1) * width * 4), y * (width * 4 + 1) + 1);
  }
  const header = new Uint8Array(13);
  new DataView(header.buffer).setUint32(0, width);
  new DataView(header.buffer).setUint32(4, height);
  header.set([8, 6], 8);
  const parts = [chunk("IHDR", header), chunk("IDAT", deflateSync(rows)), chunk("IEND")];
  const bytes = [Uint8Array.of(0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a), ...parts];
  return new Uint8Array(Buffer.concat(bytes));
}

function chunk(type: string, data: Uint8Array = new Uint8Array()): Uint8Array {
  const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
  const out = Buffer.alloc(body.length + 8);
  out.writeUInt32BE(data.length, 0);
  body.copy(out, 4);
  let crc = ~0;
  for (const byte of body) {
    crc ^= byte;
    for (let k = 0; k < 8; k++) crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
  }
  out.writeUInt32BE(~crc >>> 0, body.length + 4);
  return out;
}

type Rgb = readonly [number, number, number];

/** 斜视的方块：三个面明暗不同，外圈深色描边，背景透明但带着杂色。 */
export function cubeIcon(size: number, color: Rgb, outline: Rgb = [24, 20, 28]) {
  const data = new Uint8Array(size * size * 4);
  const half = size / 2;
  const line = Math.max(1, Math.round(size / 48));
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const [u, v] = [Math.abs(x + 0.5 - half) / half, (y + 0.5) / size];
      const inside = (margin: number) =>
        u < 0.86 - margin && v > 0.06 + margin + u * 0.25 && v < 0.94 - margin - u * 0.25;
      const shade = v < 0.56 - u * 0.25 ? 1 : x < half ? 0.82 : 0.66;
      const rgb = inside(line / half) ? color.map((c) => Math.round(c * shade)) : outline;
      data.set(inside(0) ? [...rgb, 255] : [255, 0, 255, 0], (y * size + x) * 4);
    }
  }
  return data;
}

export const ICON_MANIFEST = {
  schema_version: "resourcepack/0.1",
  name: "测试图标",
  asset_key_pattern: "test:item/{id}",
  icon_path_template: "icons/item_{id:04d}.png",
};

/** 内存里的素材包，记下读过的路径。 */
export function memoryPack(files: Record<string, BlobPart>, manifest: object = ICON_MANIFEST) {
  const reads: string[] = [];
  const all: Record<string, BlobPart> = { [PACK_MANIFEST]: JSON.stringify(manifest), ...files };
  const source: AssetPackSource = {
    async read(path) {
      reads.push(path);
      return Object.hasOwn(all, path) ? new Blob([all[path]!]) : null;
    },
  };
  return { source, reads };
}
