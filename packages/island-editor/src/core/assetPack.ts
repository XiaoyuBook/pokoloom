import { parseStrictJson } from "./strictJson";

/** 素材包清单与路径规则。只处理文字和字节，不访问文件系统或网络。 */

import { ICON_PACK_VERSION, type IconPackManifest, readIconManifest } from "./iconPack";

export const PACK_FORMAT = "pokoloom-asset-pack";
export const PACK_VERSION = "0.1";
export const PACK_MANIFEST = "pack.json";

export interface AssetEntry {
  readonly color?: string;
  readonly texture?: string;
  readonly model?: string;
}
export interface PackManifest {
  readonly name: string;
  readonly assets: ReadonlyMap<string, AssetEntry>;
}
/** 单项问题，对应物件退回默认外观。 */
export interface PackIssue {
  readonly assetKey: string;
  readonly message: string;
}

export interface ReadOptions {
  /** 本次读取允许的最大字节数；省略时由来源自行决定上限。 */
  readonly maxBytes?: number;
}

/** 素材包的文件来源。`path` 已通过检查，是包内相对路径；找不到时返回 null。 */
export interface AssetPackSource {
  read(path: string, options?: ReadOptions): Promise<Blob | null>;
}
/** 清单里写了什么。两种格式只能是其中一种。 */
export type PackContents =
  | { readonly kind: "looks"; readonly manifest: PackManifest; readonly issues: PackIssue[] }
  | { readonly kind: "icons"; readonly manifest: IconPackManifest };

export class PackError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "PackError";
  }
}

export const ASSET_KEY = /^[a-z0-9_]+:[a-z0-9_/-]+$/;
const COLOR = /^#[0-9a-fA-F]{6}$/;
const TEXTURE = /\.(?:png|jpe?g|webp)$/i;
const MODEL = /\.(?:gltf|glb)$/i;

/**
 * 核对素材包内的相对路径。拒绝网址、绝对路径、盘符、反斜杠、`.`/`..` 段，
 * 以及能在解码后变成这些内容的写法。返回可直接用于查表的路径。
 */
export function safePath(raw: string): string {
  let path: string;
  try {
    path = decodeURIComponent(raw);
  } catch {
    throw new PackError(`路径编码无效：${shown(raw)}`);
  }
  // 冒号同时排除网址协议、data: 和盘符；解码后仍有 % 说明被重复编码。
  if (/[:\\%?#\u0000-\u001f\u007f]/.test(path) || path.startsWith("/")) {
    throw new PackError(`只能引用素材包内的相对路径：${shown(raw)}`);
  }
  if (path.split("/").some((part) => /^[\s.]*$/.test(part))) {
    throw new PackError(`路径含有空的、. 或 .. 目录：${shown(raw)}`);
  }
  return path;
}
const shown = (raw: string) => (raw.length > 60 ? `${raw.slice(0, 60)}…` : raw);

/** 读取文件夹里的清单，并按内容认出是哪一种素材包。 */
export async function readPack(source: AssetPackSource): Promise<PackContents> {
  const file = await source.read(PACK_MANIFEST);
  if (!file) throw new PackError(`文件夹里没有 ${PACK_MANIFEST}`);
  return parsePack(await file.text());
}

export function parsePack(source: string): PackContents {
  const raw = parseObject(source);
  if (raw.format === undefined && raw.schema_version !== undefined) {
    return { kind: "icons", manifest: readIconManifest(raw) };
  }
  return { kind: "looks", ...readLooks(raw) };
}

/** 读取贴图与模型的清单。整体格式不对时抛错，单项不对时记入 issues 并跳过该项。 */
export function parseManifest(source: string): { manifest: PackManifest; issues: PackIssue[] } {
  return readLooks(parseObject(source));
}

function parseObject(source: string): Record<string, unknown> {
  const raw = parseStrictJson(source, (message) => new PackError(`${PACK_MANIFEST} ${message}`));
  return isObject(raw) ? raw : {};
}

function readLooks(raw: Record<string, unknown>): {
  manifest: PackManifest;
  issues: PackIssue[];
} {
  if (raw.format !== PACK_FORMAT || raw.format_version !== PACK_VERSION) {
    throw new PackError(
      `${PACK_MANIFEST} 的格式或版本不受支持（需要 ${PACK_FORMAT} ${PACK_VERSION} 或 ${ICON_PACK_VERSION}）`,
    );
  }
  if (typeof raw.name !== "string" || raw.name.trim() === "" || !isObject(raw.assets)) {
    throw new PackError(`${PACK_MANIFEST} 缺少 name 或 assets`);
  }
  const assets = new Map<string, AssetEntry>();
  const issues: PackIssue[] = [];
  for (const [assetKey, value] of Object.entries(raw.assets)) {
    try {
      if (!ASSET_KEY.test(assetKey)) throw new PackError("asset_key 格式不正确");
      assets.set(assetKey, readEntry(value));
    } catch (error) {
      issues.push({ assetKey, message: messageOf(error) });
    }
  }
  return { manifest: { name: raw.name, assets }, issues };
}

function readEntry(value: unknown): AssetEntry {
  if (!isObject(value)) throw new PackError("应为对象");
  const { color, texture, model, ...rest } = value;
  // 尺寸、占格等规则字段会落在这里：素材包无权改变它们。
  const extra = Object.keys(rest)[0];
  if (extra !== undefined) throw new PackError(`素材包只能描述外观，不支持字段 ${extra}`);
  if (color === undefined && texture === undefined && model === undefined) {
    throw new PackError("至少需要 color、texture、model 中的一项");
  }
  if (color !== undefined && !(typeof color === "string" && COLOR.test(color))) {
    throw new PackError("color 应写成 #RRGGBB");
  }
  return {
    ...(color !== undefined && { color: color as string }),
    ...(texture !== undefined && { texture: filePath(texture, TEXTURE, "png、jpg 或 webp") }),
    ...(model !== undefined && { model: filePath(model, MODEL, "gltf 或 glb") }),
  };
}

function filePath(value: unknown, kind: RegExp, expected: string): string {
  if (typeof value !== "string") throw new PackError("文件路径应为文字");
  const path = safePath(value);
  if (!kind.test(path)) throw new PackError(`文件类型应为 ${expected}：${shown(value)}`);
  return path;
}

const EMBEDDED =
  /^data:(?:application\/(?:octet-stream|gltf-buffer)|image\/(?:png|jpeg|webp));base64,[A-Za-z0-9+/=]*$/;

/**
 * 找出 glTF 中所有 `uri`（包括扩展里的），逐个交给 `resolve` 换成可加载的地址。
 * 相对路径以模型所在目录为基准；内嵌的 base64 数据保持不变。
 */
export function rewriteGltfUris(
  gltf: unknown,
  modelPath: string,
  resolve: (path: string) => string,
): unknown {
  const base = modelPath.slice(0, modelPath.lastIndexOf("/") + 1);
  const visit = (node: unknown): unknown => {
    if (Array.isArray(node)) return node.map(visit);
    if (!isObject(node)) return node;
    return Object.fromEntries(
      Object.entries(node).map(([key, value]) => {
        if (key.toLowerCase() !== "uri") return [key, visit(value)];
        if (typeof value !== "string") throw new PackError("glTF 的 uri 应为文字");
        if (EMBEDDED.test(value)) return [key, value];
        return [key, resolve(base + safePath(value))];
      }),
    );
  };
  if (!isObject(gltf)) throw new PackError("glTF 内容不是对象");
  return visit(gltf);
}

const GLB_MAGIC = 0x46546c67;
const JSON_CHUNK = 0x4e4f534a;

/** 取出 GLB 的 JSON 部分。GLB 应自包含，调用方据此确认没有外部引用。 */
export function readGlbJson(bytes: ArrayBuffer): unknown {
  const view = new DataView(bytes);
  if (bytes.byteLength < 20 || view.getUint32(0, true) !== GLB_MAGIC) {
    throw new PackError("不是有效的 GLB 文件");
  }
  const length = view.getUint32(12, true);
  if (view.getUint32(16, true) !== JSON_CHUNK || 20 + length > bytes.byteLength) {
    throw new PackError("GLB 文件不完整");
  }
  try {
    return JSON.parse(new TextDecoder().decode(new Uint8Array(bytes, 20, length)));
  } catch {
    throw new PackError("GLB 内容损坏");
  }
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
export const messageOf = (error: unknown): string =>
  error instanceof Error ? error.message : String(error);
