/** 图标资源包（resourcepack/0.1）的清单：用一条模板把物件的外观标识对应到图标文件。 */

import { ASSET_KEY, PackError, safePath } from "./assetPack";

export const ICON_PACK_VERSION = "resourcepack/0.1";

export interface IconPackManifest {
  readonly name: string;
  /** 图标在包内的路径。标识不属于这个素材包时返回 null。 */
  iconPath(assetKey: string): string | null;
}

export function readIconManifest(raw: Record<string, unknown>): IconPackManifest {
  if (raw.schema_version !== ICON_PACK_VERSION) {
    throw new PackError(`图标包的版本不受支持（需要 ${ICON_PACK_VERSION}）`);
  }
  if (typeof raw.name !== "string" || raw.name.trim() === "") {
    throw new PackError("图标包缺少 name");
  }
  const key = parseTemplate(raw.asset_key_pattern, "asset_key_pattern");
  const path = parseTemplate(raw.icon_path_template, "icon_path_template");
  if (!ASSET_KEY.test(fill(key, "1"))) {
    throw new PackError("asset_key_pattern 应写成“命名空间:路径”的样子");
  }
  // 编号只含数字，不会带来新的目录或特殊字符，所以用一个编号就能提前发现越界的模板。
  const sample = fill(path, "1");
  if (safePath(sample) !== sample) throw new PackError("icon_path_template 不能使用 % 编码");
  if (!/\.png$/i.test(sample)) throw new PackError("图标文件类型应为 png");
  return {
    name: raw.name,
    iconPath(assetKey) {
      const id = extract(key, assetKey);
      return id === null ? null : safePath(fill(path, id));
    },
  };
}

interface Template {
  readonly before: string;
  readonly after: string;
  /** 编号至少写成几位，不足时在前面补零。 */
  readonly width: number;
}

const TEMPLATE = /^([^{}]*)\{id(?::0([1-9])d)?\}([^{}]*)$/;

/** 模板里恰好有一个 `{id}` 或 `{id:0Nd}`（N 为 1 到 9），不支持其他写法。 */
function parseTemplate(raw: unknown, field: string): Template {
  const match = typeof raw === "string" && raw.length <= 256 ? TEMPLATE.exec(raw) : null;
  if (!match) throw new PackError(`${field} 须含一个 {id} 或 {id:0Nd}，不支持其他写法`);
  return { before: match[1]!, after: match[3]!, width: Number(match[2] ?? 1) };
}

const fill = ({ before, after, width }: Template, id: string) =>
  before + id.padStart(width, "0") + after;

/** 取出编号。只接受按模板写出来的那一种写法，两个标识不会指向同一个图标。 */
function extract(template: Template, text: string): string | null {
  const { before, after } = template;
  if (!text.startsWith(before) || !text.endsWith(after)) return null;
  const digits = text.slice(before.length, text.length - after.length);
  if (!/^\d{1,9}$/.test(digits)) return null;
  const id = String(Number(digits));
  return fill(template, id) === text ? id : null;
}
