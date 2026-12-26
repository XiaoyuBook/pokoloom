import {
  Box3,
  type BufferGeometry,
  LoadingManager,
  type Material,
  Matrix4,
  type Mesh,
  RepeatWrapping,
  SRGBColorSpace,
  Texture,
  Vector3,
} from "three";
import { GLTFLoader } from "three/examples/jsm/loaders/GLTFLoader.js";
import {
  type AssetEntry,
  type AssetPackSource,
  IconStore,
  PackError,
  type PackIssue,
  type Vec3,
  messageOf,
  readGlbJson,
  readPack,
  rewriteGltfUris,
} from "../core";
import type { MeshPart } from "./Batch";

export interface LoadedAsset {
  readonly color?: string;
  readonly texture?: Texture;
  readonly model?: readonly MeshPart[];
}
export interface AssetPack {
  readonly name: string;
  readonly assets: ReadonlyMap<string, LoadedAsset>;
  /** 每一条对应一个退回默认外观的物件。 */
  readonly issues: readonly PackIssue[];
  /** 图标资源包按需读取的图标；贴图与模型的素材包没有。 */
  readonly icons: IconStore | null;
}

const MAX_FILE_BYTES = 32 * 1024 * 1024;
const MAX_TEXTURE_SIDE = 4096;
const MAX_TRIANGLES = 50_000;
const CONCURRENCY = 8;
const DISPOSED_TEXTURES = new WeakSet<Texture>();
const DISPOSED_MATERIALS = new WeakSet<Material>();
const DISPOSED_GEOMETRIES = new WeakSet<BufferGeometry>();

/** 把“选择文件夹”得到的文件列表作为素材包来源。 */
export function filesSource(files: Iterable<File>): AssetPackSource {
  const byPath = new Map<string, File>();
  for (const file of files) {
    const path = file.webkitRelativePath;
    byPath.set(path ? path.slice(path.indexOf("/") + 1) : file.name, file);
  }
  return { read: async (path) => byPath.get(path) ?? null };
}

/** 载入素材包。清单不可用时抛错；单个素材有问题只影响它自己。 */
export async function loadAssetPack(
  source: AssetPackSource,
  wanted: ReadonlySet<string>,
): Promise<AssetPack> {
  const pack = await readPack(source);
  if (pack.kind === "icons") {
    const icons = new IconStore(source, pack.manifest);
    return { name: icons.name, assets: new Map(), issues: [], icons };
  }
  const { manifest, issues } = pack;
  const assets = new Map<string, LoadedAsset>();
  const queue = [...manifest.assets].filter(([key]) => wanted.has(key));
  const worker = async () => {
    for (let next = queue.pop(); next; next = queue.pop()) {
      const [assetKey, entry] = next;
      try {
        assets.set(assetKey, await loadEntry(source, entry));
      } catch (error) {
        issues.push({ assetKey, message: messageOf(error) });
      }
    }
  };
  await Promise.all(Array.from({ length: CONCURRENCY }, worker));
  issues.sort((a, b) => (a.assetKey < b.assetKey ? -1 : 1));
  return { name: manifest.name, assets, issues, icons: null };
}

async function loadEntry(source: AssetPackSource, entry: AssetEntry): Promise<LoadedAsset> {
  let model: MeshPart[] | undefined;
  let texture: Texture | undefined;
  try {
    model = entry.model === undefined ? undefined : await loadModel(source, entry.model);
    texture =
      entry.texture === undefined ? undefined : await loadTexture(await open(source, entry.texture));
    return {
      ...(entry.color !== undefined && { color: entry.color }),
      ...(texture && { texture }),
      ...(model && { model }),
    };
  } catch (error) {
    if (texture) disposeTexture(texture);
    if (model) disposeMeshParts(model);
    throw error;
  }
}

async function open(source: AssetPackSource, path: string): Promise<Blob> {
  const blob = await source.read(path);
  if (!blob) throw new PackError(`找不到文件 ${path}`);
  if (blob.size > MAX_FILE_BYTES) throw new PackError(`文件过大 ${path}`);
  return blob;
}

async function loadTexture(blob: Blob): Promise<Texture> {
  let image: ImageBitmap;
  try {
    image = await createImageBitmap(blob, { imageOrientation: "flipY" });
  } catch {
    throw new PackError("贴图损坏，无法解码");
  }
  if (Math.max(image.width, image.height) > MAX_TEXTURE_SIDE) {
    image.close();
    throw new PackError(`贴图边长不能超过 ${MAX_TEXTURE_SIDE} 像素`);
  }
  const texture = new Texture(image);
  texture.flipY = false;
  texture.colorSpace = SRGBColorSpace;
  texture.wrapS = texture.wrapT = RepeatWrapping;
  texture.anisotropy = 4;
  texture.needsUpdate = true;
  return texture;
}

async function loadModel(source: AssetPackSource, path: string): Promise<MeshPart[]> {
  const bytes = await (await open(source, path)).arrayBuffer();
  const urls = new Map<string, string>();
  let data: ArrayBuffer | string = bytes;
  try {
    if (path.toLowerCase().endsWith(".glb")) {
      rewriteGltfUris(readGlbJson(bytes), path, () => {
        throw new PackError("GLB 不能引用外部文件");
      });
    } else {
      const wanted = new Set<string>();
      const parsed = parseJson(new TextDecoder().decode(bytes));
      rewriteGltfUris(parsed, path, (file) => {
        wanted.add(file);
        return file;
      });
      for (const file of wanted) urls.set(file, URL.createObjectURL(await open(source, file)));
      data = JSON.stringify(rewriteGltfUris(parsed, path, (file) => urls.get(file)!));
    }
    return await parseGltf(data);
  } finally {
    for (const url of urls.values()) URL.revokeObjectURL(url);
  }
}

function parseJson(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    throw new PackError("glTF 不是有效的 JSON");
  }
}

async function parseGltf(data: ArrayBuffer | string): Promise<MeshPart[]> {
  const manager = new LoadingManager();
  // 引用已在解析前改写；这里再兜底一次，任何其他地址都不会发出请求。
  manager.setURLModifier((url) => (/^(?:blob|data):/.test(url) ? url : "data:,"));
  let broken = false;
  manager.onError = () => {
    broken = true;
  };
  let scene;
  try {
    ({ scene } = await new GLTFLoader(manager).parseAsync(data, ""));
  } catch {
    throw new PackError("模型损坏，或使用了不支持的 glTF 扩展");
  }
  // GLTFLoader 遇到坏贴图只打印日志，这里按整项失败处理。
  if (broken) {
    disposeScene(scene);
    throw new PackError("模型引用的数据损坏");
  }

  const parts: MeshPart[] = [];
  const originals = new Set<BufferGeometry>();
  let triangles = 0;
  try {
    scene.updateMatrixWorld(true);
    scene.traverse((node) => {
      const mesh = node as Mesh;
      if (!mesh.isMesh) return;
      const original = mesh.geometry;
      triangles += (original.index ?? original.getAttribute("position")).count / 3;
      if (triangles > MAX_TRIANGLES) throw new PackError(`模型超过 ${MAX_TRIANGLES} 个三角形`);
      const geometry = original.clone().applyMatrix4(mesh.matrixWorld);
      if (!originals.has(original)) {
        originals.add(original);
        disposeGeometry(original);
      }
      if (!geometry.getAttribute("normal")) geometry.computeVertexNormals();
      parts.push({ geometry, material: mesh.material as Material });
    });
    if (parts.length === 0) throw new PackError("模型里没有可显示的网格");
    if (triangles > MAX_TRIANGLES) throw new PackError(`模型超过 ${MAX_TRIANGLES} 个三角形`);
    return parts;
  } catch (error) {
    disposeMeshParts(parts);
    disposeScene(scene);
    if (error instanceof PackError) throw error;
    throw new PackError("模型损坏，或使用了不支持的 glTF 扩展");
  }
}

/**
 * 把模型等比缩放到目录尺寸以内，底面居中。
 * 素材包因此只能改变样子，画面上的占地仍由目录决定。
 */
export function fitModel(parts: readonly MeshPart[], size: Vec3): MeshPart[] {
  const bounds = new Box3();
  for (const { geometry } of parts) {
    geometry.computeBoundingBox();
    bounds.union(geometry.boundingBox!);
  }
  const extent = bounds.getSize(new Vector3());
  const ratios = (["x", "y", "z"] as const).flatMap((k) =>
    extent[k] > 1e-6 ? [size[k] / extent[k]] : [],
  );
  const scale = Math.min(...ratios);
  if (!Number.isFinite(scale)) return [];
  const center = bounds.getCenter(new Vector3());
  const transform = new Matrix4()
    .makeScale(scale, scale, scale)
    .multiply(new Matrix4().makeTranslation(-center.x, -bounds.min.y, -center.z));
  return parts.map(({ geometry, material }) => ({
    geometry: (geometry.clone() as BufferGeometry).applyMatrix4(transform),
    material,
  }));
}

export function disposePack(pack: AssetPack): void {
  pack.icons?.dispose();
  const textures = new Set<Texture>();
  const materials = new Set<Material>();
  const geometries = new Set<BufferGeometry>();
  for (const { texture, model } of pack.assets.values()) {
    if (texture) disposeTexture(texture, textures);
    if (model) disposeMeshParts(model, textures, materials, geometries);
  }
}

function disposeTexture(texture: Texture, seen = new Set<Texture>()): void {
  if (seen.has(texture) || DISPOSED_TEXTURES.has(texture)) return;
  seen.add(texture);
  DISPOSED_TEXTURES.add(texture);
  const image = texture.image as Partial<ImageBitmap> | undefined;
  if (typeof image?.close === "function") image.close();
  texture.dispose();
}

function disposeMeshParts(
  parts: readonly MeshPart[],
  textures = new Set<Texture>(),
  materials = new Set<Material>(),
  geometries = new Set<BufferGeometry>(),
): void {
  for (const { geometry, material } of parts) {
    if (!geometries.has(geometry) && !DISPOSED_GEOMETRIES.has(geometry)) {
      geometries.add(geometry);
      disposeGeometry(geometry);
    }
    disposeMaterial(material, textures, materials);
  }
}

function disposeMaterial(
  value: Material | readonly Material[],
  textures: Set<Texture>,
  materials: Set<Material>,
): void {
  for (const material of Array.isArray(value) ? value : [value]) {
    if (materials.has(material) || DISPOSED_MATERIALS.has(material)) continue;
    materials.add(material);
    DISPOSED_MATERIALS.add(material);
    for (const property of Object.values(material)) {
      if (property instanceof Texture) disposeTexture(property, textures);
    }
    material.dispose();
  }
}

function disposeGeometry(geometry: BufferGeometry): void {
  if (DISPOSED_GEOMETRIES.has(geometry)) return;
  DISPOSED_GEOMETRIES.add(geometry);
  geometry.dispose();
}

function disposeScene(scene: { traverse(callback: (node: unknown) => void): void }): void {
  const textures = new Set<Texture>();
  const materials = new Set<Material>();
  const geometries = new Set<BufferGeometry>();
  scene.traverse((node) => {
    const mesh = node as Mesh;
    if (!mesh.isMesh) return;
    if (!geometries.has(mesh.geometry)) {
      geometries.add(mesh.geometry);
      disposeGeometry(mesh.geometry);
    }
    disposeMaterial(mesh.material as Material, textures, materials);
  });
}
