import {
  AmbientLight,
  BoxGeometry,
  BufferGeometry,
  CanvasTexture,
  Color,
  DataTexture,
  DirectionalLight,
  DoubleSide,
  Float32BufferAttribute,
  Group,
  HemisphereLight,
  MOUSE,
  Matrix4,
  Mesh,
  MeshBasicMaterial,
  MeshStandardMaterial,
  PCFShadowMap,
  PerspectiveCamera,
  Raycaster,
  SRGBColorSpace,
  Scene,
  type ShaderMaterial,
  Spherical,
  Sprite,
  SpriteMaterial,
  TOUCH,
  UnsignedByteType,
  Vector2,
  Vector3,
  WebGLRenderer,
} from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import {
  type Box,
  type Change,
  type EditorSession,
  type Piece,
  type Placeable,
  type Rotation,
  type SessionState,
  type Vec3,
  add,
  fromBox,
  inBounds,
  raycastCells,
  vec,
} from "../core";
import { Batch, type MeshPart } from "./Batch";
import { CELL, FRAME, frameMaterial, gridMaterial, markerMaterial } from "./materials";
import { IconColors } from "./iconColors";
import { boxMatrix, pieceMatrix } from "./orientation";
import type { AssetPack } from "./packLoader";
import { fitModel } from "./packLoader";
import { type Palette, readPalette } from "./palette";
import { buildShape, chamferBox, defaultColor, shapeKind } from "./shapes";

interface Appearance {
  /** 相同 key 的物件共用一个实例批次。 */
  readonly key: string;
  readonly parts: readonly MeshPart[];
  readonly color: Color;
}

const HOME = { polar: 0.92, azimuth: 0.62 };
const DRAG_PX = 5;
/** 预览逐个画框的上限，超过后只画整体范围。 */
const MAX_PREVIEW_BOXES = 400;

/** Three.js 画面。读取会话状态并把指针操作交回会话，自身不保存计划。 */
export class IslandView {
  readonly #session: EditorSession;
  readonly #host: HTMLElement;
  readonly #renderer: WebGLRenderer;
  readonly #scene = new Scene();
  readonly #camera = new PerspectiveCamera(34, 1, 0.1, 4000);
  readonly #controls: OrbitControls;
  readonly #sun = new DirectionalLight(0xfff4e2, 2.6);
  readonly #cleanup: (() => void)[] = [];

  #seen: SessionState;
  #palette: Palette;
  #pack: AssetPack | null = null;
  readonly #appearances = new Map<string, Appearance>();
  readonly #iconColors = new IconColors((assetKeys) => this.#recolor(assetKeys));
  /** 外观创建的几何体与材质，换素材包时释放。 */
  #owned: { dispose(): void }[] = [];
  readonly #batches = new Map<string, Batch>();
  readonly #placed = new Map<number, Batch>();
  readonly #frame: ShaderMaterial;
  readonly #frames: Batch;
  readonly #legal: { material: ShaderMaterial; batch: Batch };
  readonly #illegal: { material: ShaderMaterial; batch: Batch };
  readonly #cursor: { material: ShaderMaterial; batch: Batch };
  readonly #ghost = new Group();
  #ghostOwned: { dispose(): void }[] = [];
  #ground = new Group();
  #groundOwned: { dispose(): void }[] = [];
  #scaleSprites: Sprite[] = [];
  #disposed = false;
  #grid: { mesh: Mesh; material: ShaderMaterial; cells: DataTexture } | null = null;
  #frameRequest = 0;
  #animation: (() => boolean) | null = null;

  constructor(host: HTMLElement, session: EditorSession) {
    this.#host = host;
    this.#session = session;
    this.#seen = session.state;
    this.#palette = readPalette(host);
    this.#renderer = new WebGLRenderer({ antialias: true, alpha: true });
    this.#renderer.setPixelRatio(Math.min(devicePixelRatio, 2));
    this.#renderer.shadowMap.enabled = true;
    this.#renderer.shadowMap.type = PCFShadowMap;
    this.#renderer.shadowMap.autoUpdate = false;
    const canvas = this.#renderer.domElement;
    canvas.className = "pl-island-canvas";
    host.append(canvas);

    this.#sun.castShadow = true;
    this.#sun.shadow.mapSize.set(2048, 2048);
    this.#sun.shadow.bias = -0.0004;
    this.#sun.shadow.normalBias = 0.03;
    this.#scene.add(
      this.#sun,
      this.#sun.target,
      new HemisphereLight(0xdfeaf2, 0x55503f, 1.35),
      new AmbientLight(0xffffff, 0.25),
      this.#ground,
      this.#ghost,
    );

    const edges = this.#keep(unitBox());
    this.#frame = this.#keep(frameMaterial());
    this.#frames = new Batch(this.#scene, [{ geometry: edges, material: this.#frame }], (m) => {
      m.renderOrder = 2;
    });
    const marker = (hatch: boolean, fill: number, order: number) => {
      const material = this.#keep(markerMaterial(new Color(), { hatch, fill }));
      const batch = new Batch(this.#scene, [{ geometry: edges, material }], (m) => {
        m.renderOrder = order;
      });
      return { material, batch };
    };
    this.#legal = marker(false, 0.1, 3);
    this.#illegal = marker(true, 0.22, 4);
    this.#cursor = marker(false, 0.06, 3);

    // 先于 OrbitControls 注册，便于决定一次按下是编辑还是转动视角。
    this.#listen(canvas, "pointerdown", this.#onDown);
    this.#controls = new OrbitControls(this.#camera, canvas);
    this.#controls.maxPolarAngle = Math.PI * 0.49;
    this.#controls.mouseButtons = { LEFT: null, MIDDLE: MOUSE.PAN, RIGHT: MOUSE.ROTATE };
    this.#controls.addEventListener("change", this.invalidate);
    this.#listen(canvas, "pointermove", this.#onMove);
    this.#listen(canvas, "pointerup", this.#onUp);
    this.#listen(canvas, "pointercancel", this.#onCancel);
    this.#listen(canvas, "lostpointercapture", this.#onCancel);
    this.#listen(canvas, "pointerleave", () => {
      if (!this.#press) this.#session.hover(null);
    });
    this.#listen(canvas, "contextmenu", (e) => e.preventDefault());

    const resize = new ResizeObserver(() => this.#resize());
    resize.observe(host);
    this.#cleanup.push(() => resize.disconnect());
    const retheme = () => this.#applyPalette();
    const theme = new MutationObserver(retheme);
    for (let el: Element | null = host; el; el = el.parentElement) {
      theme.observe(el, { attributes: true, attributeFilter: ["class", "style", "data-theme"] });
    }
    const scheme = matchMedia("(prefers-color-scheme: dark)");
    scheme.addEventListener("change", retheme);
    this.#cleanup.push(
      () => theme.disconnect(),
      () => scheme.removeEventListener("change", retheme),
      session.subscribe(() => this.#sync()),
      session.onPlanChange((change) => this.#onPlan(change)),
    );

    this.#rebuildGround();
    this.#applyPalette();
    this.#resetPieces();
    this.#syncPreview();
    this.#resize();
    this.resetCamera(false);
  }

  dispose(): void {
    if (this.#disposed) return;
    this.#disposed = true;
    this.#iconColors.use(null);
    cancelAnimationFrame(this.#frameRequest);
    for (const undo of this.#cleanup) undo();
    this.#controls.dispose();
    this.#clearPieces();
    this.#clearGhost();
    this.#clearScale();
    for (const b of [this.#frames, this.#legal.batch, this.#illegal.batch, this.#cursor.batch]) {
      b.dispose();
    }
    for (const o of [...this.#owned, ...this.#groundOwned, ...this.#kept]) o.dispose();
    this.#sun.dispose();
    this.#renderer.dispose();
    this.#renderer.domElement.remove();
  }

  /** 更换素材包只重建外观，不接触计划。 */
  setPack(pack: AssetPack | null): void {
    if (pack === this.#pack) return;
    this.#pack = pack;
    this.#clearPieces();
    this.#clearGhost();
    for (const o of this.#owned) o.dispose();
    this.#owned = [];
    this.#appearances.clear();
    this.#iconColors.use(pack?.icons ?? null);
    this.#resetPieces();
    this.#syncPreview();
  }

  resetCamera(animate = true): void {
    this.#look(HOME.polar, HOME.azimuth, true, animate);
  }
  topView(): void {
    this.#look(0, 0, true, true);
  }
  orbit(azimuth: number, polar: number): void {
    const now = this.#spherical();
    const next = Math.min(this.#controls.maxPolarAngle, Math.max(0, now.phi + polar));
    this.#look(next, now.theta + azimuth, false, false);
  }
  zoom(factor: number): void {
    const now = this.#spherical();
    now.radius *= factor;
    this.#camera.position.setFromSpherical(now).add(this.#controls.target);
    this.#controls.update();
    this.invalidate();
  }
  /** 屏幕“向右、向下”最接近的网格方向，用于方向键。 */
  screenAxes(): { right: Vec3; down: Vec3 } {
    const quarter = Math.round(this.#spherical().theta / (Math.PI / 2));
    const [c, s] = [
      Math.round(Math.cos((quarter * Math.PI) / 2)),
      Math.round(Math.sin((quarter * Math.PI) / 2)),
    ];
    return { right: vec(c + 0, 0, -s + 0), down: vec(s + 0, 0, c + 0) };
  }

  readonly invalidate = (): void => {
    this.#frameRequest ||= requestAnimationFrame(() => {
      this.#frameRequest = 0;
      if (this.#animation && !this.#animation()) this.#animation = null;
      this.#renderer.render(this.#scene, this.#camera);
      if (this.#animation) this.invalidate();
    });
  };

  // ---- 状态同步 ----

  #sync(): void {
    const was = this.#seen;
    const now = this.#session.state;
    this.#seen = now;
    if ((was.corner && !now.corner) || (was.grab && !now.grab)) this.#clearPress();
    if (now.plan !== was.plan) return; // 随后的计划事件会整体重建。
    if (now.layer !== was.layer || now.view !== was.view) this.#syncVisible();
    if (now.layer !== was.layer || now.site !== was.site) this.#syncGrid();
    if (now.site !== was.site) {
      for (const id of this.#placed.keys()) this.#restyle(id);
    } else if (now.selection !== was.selection) {
      for (const id of was.selection) if (!now.selection.has(id)) this.#restyle(id);
      for (const id of now.selection) if (!was.selection.has(id)) this.#restyle(id);
    }
    if (now.preview !== was.preview || now.cursor !== was.cursor || now.layer !== was.layer) {
      this.#syncPreview();
    }
    this.invalidate();
  }

  #onPlan(change: Change | null): void {
    if (change) {
      for (const p of change.removed) this.#hide(p.id);
      for (const p of change.added) this.#show(p);
      this.#shadowsChanged();
      return;
    }
    this.#seen = this.#session.state;
    this.#rebuildGround();
    this.#applyPalette();
    this.#resetPieces();
    this.#syncPreview();
    this.resetCamera(false);
  }

  #resetPieces(): void {
    this.#clearPieces();
    for (const piece of this.#seen.plan.pieces.values()) this.#show(piece);
    this.#shadowsChanged();
  }
  #clearPieces(): void {
    for (const batch of this.#batches.values()) batch.dispose();
    this.#batches.clear();
    this.#placed.clear();
    this.#frames.clear();
  }

  #syncVisible(): void {
    for (const piece of this.#seen.plan.pieces.values()) {
      const visible = this.#session.visible(piece);
      if (visible === this.#placed.has(piece.id)) continue;
      if (visible) this.#show(piece);
      else this.#hide(piece.id);
    }
    this.#shadowsChanged();
  }

  #show(piece: Piece): void {
    if (this.#placed.has(piece.id) || !this.#session.visible(piece)) return;
    const { plan } = this.#seen;
    const placeable = plan.catalog.placeables.get(piece.placeableId)!;
    const look = this.#appearance(placeable);
    let batch = this.#batches.get(look.key);
    if (!batch) {
      batch = new Batch(this.#scene, look.parts, (m) => {
        m.castShadow = m.receiveShadow = true;
      });
      this.#batches.set(look.key, batch);
    }
    const box = plan.boxOf(piece);
    const matrix = pieceMatrix(box, piece.rotation, plan.bounds.min, SCRATCH);
    batch.add(piece.id, matrix, pieceColor(piece, look));
    this.#placed.set(piece.id, batch);
    this.#frames.add(piece.id, boxMatrix(box, plan.bounds.min, SCRATCH), this.#style(piece));
  }
  #hide(id: number): void {
    this.#placed.get(id)?.remove(id);
    if (this.#placed.delete(id)) this.#frames.remove(id);
  }
  #restyle(id: number): void {
    const piece = this.#seen.plan.pieces.get(id);
    if (piece && this.#placed.has(id)) this.#frames.setColor(id, this.#style(piece));
  }
  #style(piece: Piece): Color {
    const { selection, site, plan } = this.#seen;
    if (selection.has(piece.id)) return STYLE.selected;
    return site?.confirmed(plan.boxOf(piece)) ? STYLE.confirmed : STYLE.plan;
  }

  #appearance(p: Placeable): Appearance {
    const cached = this.#appearances.get(p.id);
    if (cached) return cached;
    const look = this.#packAppearance(p) ?? this.#defaultAppearance(p);
    this.#appearances.set(p.id, look);
    return look;
  }
  #packAppearance(p: Placeable): Appearance | null {
    const asset = this.#pack?.assets.get(p.assetKey);
    if (!asset) return null;
    const color = asset.color === undefined ? null : new Color(asset.color);
    if (asset.model) {
      const parts = fitModel(asset.model, p.size);
      if (parts.length === 0) return null;
      for (const part of parts) this.#owned.push(part.geometry);
      return { key: `model:${p.id}`, parts, color: color ?? new Color(1, 1, 1) };
    }
    if (!asset.texture) return { ...this.#defaultAppearance(p), color: color! };
    const { x, y, z } = p.size;
    const geometry = chamferBox([x, y, z], [0, y / 2, 0], 0.04);
    const material = new MeshStandardMaterial({ map: asset.texture, roughness: 0.85 });
    this.#owned.push(geometry, material);
    return {
      key: `texture:${p.id}`,
      parts: [{ geometry, material }],
      color: color ?? new Color(1, 1, 1),
    };
  }
  #defaultAppearance(p: Placeable): Appearance {
    const kind = shapeKind(p);
    const key = `${kind}:${p.size.x}x${p.size.y}x${p.size.z}`;
    const shared = [...this.#appearances.values()].find((a) => a.key === key);
    const color = this.#baseColor(p);
    if (shared) return { ...shared, color };
    const geometry = buildShape(kind, p.size);
    const material = new MeshStandardMaterial({ vertexColors: true, roughness: 0.82 });
    this.#owned.push(geometry, material);
    return { key, parts: [{ geometry, material }], color };
  }

  #baseColor(p: Placeable): Color {
    const icon = this.#iconColors.get(p.assetKey);
    return icon === null ? defaultColor(p) : new Color(icon);
  }

  /** 取到图标主色之前先用默认颜色，取到后只换颜色，不动几何体。 */
  #recolor(assetKeys: ReadonlySet<string>): void {
    const { plan } = this.#seen;
    const changed = new Set<string>();
    for (const [id, look] of this.#appearances) {
      const placeable = plan.catalog.placeables.get(id);
      if (!placeable || !assetKeys.has(placeable.assetKey)) continue;
      this.#appearances.set(id, { ...look, color: this.#baseColor(placeable) });
      changed.add(id);
    }
    for (const [id, batch] of this.#placed) {
      const piece = plan.pieces.get(id);
      if (!piece || !changed.has(piece.placeableId)) continue;
      batch.setColor(id, pieceColor(piece, this.#appearances.get(piece.placeableId)!));
    }
    this.#syncPreview();
  }

  // ---- 预览 ----

  #syncPreview(): void {
    const { preview, plan, cursor, layer } = this.#seen;
    const origin = plan.bounds.min;
    for (const m of [this.#legal, this.#illegal, this.#cursor]) m.batch.clear();
    this.#clearGhost();
    this.invalidate();
    if (cursor && !preview) {
      const box = { min: { ...cursor, y: layer }, size: vec(1, 0.02, 1) };
      this.#cursor.batch.add(0, boxMatrix(box, origin, SCRATCH), STYLE.plan);
    }
    if (!preview) return;
    const blocked = preview.problems.length > 0;
    if (preview.kind === "pick") {
      this.#cursor.batch.add(0, boxMatrix(preview.box, origin, SCRATCH), STYLE.plan);
      return;
    }
    const each = preview.drafts.length > 0 && preview.drafts.length <= MAX_PREVIEW_BOXES;
    const boxes = each ? preview.drafts.map((d) => plan.boxOf(d)) : [preview.box];
    const cells = preview.problems.flatMap((p) => p.cells);
    const target = blocked && cells.length === 0 ? this.#illegal : this.#legal;
    boxes.forEach((box, i) => target.batch.add(i, boxMatrix(box, origin, SCRATCH), STYLE.plan));
    cells.forEach((cell, i) =>
      this.#illegal.batch.add(i, boxMatrix({ min: cell, size: ONE }, origin, SCRATCH), STYLE.plan),
    );
    this.#legal.material.uniforms.color!.value = blocked
      ? this.#palette.danger
      : this.#palette.plan;
    if (preview.drafts.length === 1) {
      const draft = preview.drafts[0]!;
      this.#addGhost(draft.placeableId, plan.boxOf(draft), draft.rotation, blocked);
    }
  }

  #addGhost(
    placeableId: string,
    box: { min: Vec3; size: Vec3 },
    rotation: Rotation,
    blocked: boolean,
  ): void {
    const { plan } = this.#seen;
    const placeable = plan.catalog.placeables.get(placeableId)!;
    const look = this.#appearance(placeable);
    const matrix = pieceMatrix(box, rotation, plan.bounds.min);
    for (const { geometry, material } of look.parts) {
      const clone = material.clone() as MeshStandardMaterial;
      clone.transparent = true;
      clone.opacity = 0.62;
      clone.depthWrite = false;
      if (clone.color) clone.color.multiply(blocked ? this.#palette.danger : look.color);
      const mesh = new Mesh(geometry, clone);
      mesh.applyMatrix4(matrix);
      this.#ghost.add(mesh);
      this.#ghostOwned.push(clone);
    }
    // 箭头指向物件正面（0° 时朝 +z）。
    const arrow = new BufferGeometry();
    const z = placeable.size.z / 2 + 0.2;
    arrow.setAttribute(
      "position",
      new Float32BufferAttribute([-0.36, 0.03, z, 0, 0.03, z + 0.5, 0.36, 0.03, z], 3),
    );
    const mesh = new Mesh(arrow, this.#arrow);
    this.#arrow.color.copy(blocked ? this.#palette.danger : this.#palette.plan);
    mesh.applyMatrix4(matrix);
    mesh.renderOrder = 5;
    this.#ghost.add(mesh);
    this.#ghostOwned.push(arrow);
  }
  readonly #kept: { dispose(): void }[] = [];
  readonly #arrow = this.#keep(
    new MeshBasicMaterial({ side: DoubleSide, depthTest: false, transparent: true }),
  );

  #clearGhost(): void {
    this.#ghost.clear();
    for (const o of this.#ghostOwned) o.dispose();
    this.#ghostOwned = [];
  }

  // ---- 地面 ----

  #rebuildGround(): void {
    this.#clearScale();
    for (const o of this.#groundOwned) o.dispose();
    this.#groundOwned = [];
    this.#ground.clear();
    const own = <T extends { dispose(): void }>(o: T): T => {
      this.#groundOwned.push(o);
      return o;
    };
    const { x: w, y: h, z: d } = this.#seen.plan.bounds.size;

    const base = new Mesh(
      own(chamferBox([w + 0.8, 0.4, d + 0.8], [w / 2, -0.21, d / 2], 0.08)),
      own(new MeshStandardMaterial({ roughness: 1 })),
    );
    base.name = "base";
    base.receiveShadow = true;
    const quad = own(new BufferGeometry());
    quad.setAttribute(
      "position",
      new Float32BufferAttribute([0, 0, 0, 0, 0, d, w, 0, d, w, 0, 0], 3),
    );
    quad.setAttribute("uv", new Float32BufferAttribute([0, 0, 0, 1, 1, 1, 1, 0], 2));
    quad.setIndex([0, 1, 2, 0, 2, 3]);
    const cells = own(new DataTexture(new Uint8Array(w * d * 4), w, d));
    cells.type = UnsignedByteType;
    const material = own(gridMaterial(new Vector2(w, d), cells));
    const mesh = new Mesh(quad, material);
    mesh.renderOrder = 1;
    this.#grid = { mesh, material, cells };
    this.#ground.add(base, mesh);

    // 光照范围贴合整片网格。
    const reach = Math.hypot(w, h, d) / 2 + 2;
    const center = new Vector3(w / 2, Math.min(h, 12) / 2, d / 2);
    this.#sun.target.position.copy(center);
    this.#sun.position.copy(center).add(new Vector3(-0.62, 1, 0.42).multiplyScalar(reach * 1.6));
    const shadow = this.#sun.shadow.camera;
    Object.assign(shadow, { left: -reach, right: reach, top: reach, bottom: -reach });
    shadow.near = 0.1;
    shadow.far = reach * 4;
    shadow.updateProjectionMatrix();
    this.#controls.maxDistance = Math.max(60, Math.hypot(w, d) * 4);
    this.#controls.minDistance = 3;
    this.#syncGrid();
  }

  #syncGrid(): void {
    const grid = this.#grid;
    if (!grid) return;
    const { plan, layer, site } = this.#seen;
    const { min, size } = plan.bounds;
    grid.mesh.position.y = layer - min.y + 0.012;
    grid.material.uniforms.veil!.value = layer > min.y ? 0.35 : 0;
    const zones = plan.zones
      .filter((z) => z.kind !== "place")
      .map((z) => ({
        kind: z.kind === "keep" ? CELL.keep : CELL.mustBeEmpty,
        box: fromBox(z.bounds),
      }));
    const data = grid.cells.image.data as Uint8Array;
    for (let z = 0; z < size.z; z++) {
      for (let x = 0; x < size.x; x++) {
        const cell = vec(min.x + x, layer, min.z + z);
        data[(z * size.x + x) * 4] = site ? CELL[site.at(cell)] : CELL.none;
      }
    }
    writeZoneCells(data, size, min, layer, zones);
    grid.cells.needsUpdate = true;
    this.invalidate();
  }

  /** 沿近侧和左侧标出坐标刻度。 */
  #rebuildScale(): void {
    this.#clearScale();
    const { min, size } = this.#seen.plan.bounds;
    // 岛越大，复位后离得越远，字号随之放大。
    const scale = Math.max(1, Math.max(size.x, size.z) / 24);
    const gap = 1.1 * scale;
    const label = (text: string, x: number, z: number) => {
      const sprite = textSprite(text, this.#palette.muted);
      sprite.scale.multiplyScalar(scale);
      sprite.position.set(x, 0.05, z);
      this.#ground.add(sprite);
      this.#scaleSprites.push(sprite);
    };
    for (const [axis, length] of [
      ["x", size.x],
      ["z", size.z],
    ] as const) {
      const step = [5, 10, 20, 50, 100].find((s) => length / s <= 12) ?? 200;
      for (let i = 0; i < length; i++) {
        if ((min[axis] + i) % step !== 0) continue;
        if (axis === "x") label(String(min.x + i), i + 0.5, size.z + gap);
        else label(String(min.z + i), -gap, i + 0.5);
      }
    }
    label("X", size.x + gap, size.z + gap);
    label("Z", -gap, size.z + gap);
  }

  #applyPalette(): void {
    const p = (this.#palette = readPalette(this.#host));
    const set = (m: ShaderMaterial, values: Record<string, Color>) => {
      for (const [k, v] of Object.entries(values)) m.uniforms[k]!.value = v;
    };
    set(this.#frame, { plan: p.plan, confirmed: p.accent, selected: p.text });
    set(this.#illegal.material, { color: p.danger });
    set(this.#cursor.material, { color: p.text });
    if (this.#grid) {
      set(this.#grid.material, {
        minor: p.border.clone().lerp(p.muted, 0.3),
        major: p.muted,
        muted: p.muted,
        confirmed: p.accent,
        surface: p.bg,
      });
    }
    const base = this.#ground.getObjectByName("base") as Mesh<BufferGeometry, MeshStandardMaterial>;
    base?.material.color.copy(p["surface-2"]);
    this.#rebuildScale();
    this.#syncPreview();
  }

  // ---- 相机 ----

  #spherical(): Spherical {
    return new Spherical().setFromVector3(this.#camera.position.clone().sub(this.#controls.target));
  }

  #look(polar: number, azimuth: number, fit: boolean, animate: boolean): void {
    const { size } = this.#seen.plan.bounds;
    const from = this.#spherical();
    const fromTarget = this.#controls.target.clone();
    const target = fit ? new Vector3(size.x / 2, 0, size.z / 2) : fromTarget.clone();
    const tan = Math.tan((this.#camera.fov * Math.PI) / 360);
    const span = Math.hypot(size.x, size.z) / 2 + 1.5;
    const radius = fit
      ? Math.max(
          8,
          (span / (tan * Math.min(1, this.#camera.aspect))) *
            (polar < 0.1 ? 0.95 : this.#camera.aspect < 1 ? 1.1 : 0.88),
        )
      : from.radius;
    // 走较短的一侧转过去。
    const turnBy = Math.atan2(Math.sin(azimuth - from.theta), Math.cos(azimuth - from.theta));
    const place = (t: number) => {
      const s = new Spherical(
        from.radius + (radius - from.radius) * t,
        Math.max(1e-4, from.phi + (polar - from.phi) * t),
        from.theta + turnBy * t,
      );
      this.#controls.target.lerpVectors(fromTarget, target, t);
      this.#camera.position.setFromSpherical(s).add(this.#controls.target);
      this.#camera.lookAt(this.#controls.target);
      this.#controls.update();
    };
    if (!animate || matchMedia("(prefers-reduced-motion: reduce)").matches) {
      this.#animation = null;
      place(1);
    } else {
      const start = performance.now();
      this.#animation = () => {
        const t = Math.min(1, (performance.now() - start) / 260);
        place(1 - (1 - t) ** 3);
        return t < 1;
      };
    }
    this.invalidate();
  }

  #resize(): void {
    const { clientWidth: w, clientHeight: h } = this.#host;
    if (w === 0 || h === 0) return;
    this.#camera.aspect = w / h;
    this.#camera.updateProjectionMatrix();
    this.#renderer.setSize(w, h, false);
    this.invalidate();
  }

  #shadowsChanged(): void {
    this.#renderer.shadowMap.needsUpdate = true;
    this.invalidate();
  }

  // ---- 指针 ----

  #press: {
    id: number;
    x: number;
    y: number;
    kind: "tap" | "area" | "piece" | "orbit";
    /** 拖动所在的水平面。 */
    y0: number;
    cell: Vec3 | null;
    dragging: boolean;
  } | null = null;
  readonly #raycaster = new Raycaster();

  #ray(e: PointerEvent): { origin: Vector3; direction: Vector3 } {
    const r = this.#renderer.domElement.getBoundingClientRect();
    const at = new Vector2(
      ((e.clientX - r.left) / r.width) * 2 - 1,
      1 - ((e.clientY - r.top) / r.height) * 2,
    );
    this.#raycaster.setFromCamera(at, this.#camera);
    return this.#raycaster.ray;
  }
  /** 射线与高度 y 的水平面相交的格，可能在范围之外。 */
  #planeCell(e: PointerEvent, y: number): Vec3 | null {
    const { origin, direction } = this.#ray(e);
    const { min } = this.#seen.plan.bounds;
    const t = (y - min.y - origin.y) / direction.y;
    if (!(t > 0) || !Number.isFinite(t)) return null;
    return vec(
      Math.floor(origin.x + direction.x * t) + min.x,
      y,
      Math.floor(origin.z + direction.z * t) + min.z,
    );
  }
  #layerCell(e: PointerEvent): Vec3 | null {
    const cell = this.#planeCell(e, this.#seen.layer);
    return cell && inBounds(this.#seen.plan, cell) ? cell : null;
  }
  #pick(e: PointerEvent): { piece: Piece; cell: Vec3 } | undefined {
    const { plan } = this.#seen;
    const { origin, direction } = this.#ray(e);
    return raycastCells(origin, direction, plan.bounds.size, (x, y, z) => {
      const cell = add(vec(x, y, z), plan.bounds.min);
      const piece = plan.pieceAt(cell);
      return piece && this.#session.visible(piece) ? { piece, cell } : undefined;
    });
  }

  readonly #onDown = (e: PointerEvent): void => {
    if (this.#press) {
      // 第二根手指按下：放弃编辑，交给视角控制。
      this.#abort();
      return;
    }
    if (e.button !== 0) return;
    const { tool } = this.#seen;
    const base = { id: e.pointerId, x: e.clientX, y: e.clientY, dragging: false };
    let kind: "tap" | "area" | "piece" | "orbit" = "tap";
    let y0 = this.#seen.layer;
    let cell = this.#layerCell(e);
    if (tool === "area" || (tool === "select" && e.shiftKey && !this.#pick(e))) {
      kind = cell ? "area" : "orbit";
      if (cell) this.#session.startArea(cell);
    } else if (tool === "select") {
      const hit = this.#pick(e);
      kind = hit ? "piece" : "orbit";
      if (hit) {
        ({ cell } = hit);
        y0 = hit.cell.y;
        if (e.shiftKey) this.#session.select([hit.piece.id], true);
        else if (!this.#seen.selection.has(hit.piece.id)) this.#session.select([hit.piece.id]);
      }
    }
    this.#press = { ...base, kind, y0, cell };
    const editing = kind === "area" || kind === "piece";
    this.#controls.enabled = !editing;
    this.#controls.mouseButtons.LEFT = kind === "orbit" ? MOUSE.ROTATE : null;
    this.#controls.touches.ONE = TOUCH.ROTATE;
    if (editing) this.#renderer.domElement.setPointerCapture(e.pointerId);
  };

  readonly #onMove = (e: PointerEvent): void => {
    const press = this.#press;
    if (!press) {
      if (e.buttons === 0) this.#session.hover(this.#layerCell(e));
      return;
    }
    if (press.id !== e.pointerId) return;
    press.dragging ||= Math.hypot(e.clientX - press.x, e.clientY - press.y) > DRAG_PX;
    if (press.kind === "area") {
      const cell = this.#layerCell(e);
      if (cell) this.#session.hover(cell);
    } else if (press.kind === "piece" && press.dragging && press.cell) {
      if (!this.#seen.grab) this.#session.startMove(press.cell);
      const cell = this.#planeCell(e, press.y0);
      if (cell) this.#session.hover(cell);
    }
  };

  readonly #onUp = (e: PointerEvent): void => {
    const press = this.#press;
    if (!press || press.id !== e.pointerId) return;
    this.#press = null;
    this.#controls.enabled = true;
    if (press.kind === "area" || (press.kind === "piece" && this.#seen.grab)) {
      this.#session.apply();
    } else if (press.kind === "orbit" && !press.dragging) {
      this.#session.select([]);
    } else if (press.kind === "tap" && !press.dragging) {
      this.#session.hover(this.#layerCell(e));
      this.#session.apply();
    }
  };
  readonly #onCancel = (e: PointerEvent): void => {
    if (this.#press?.id === e.pointerId) this.#abort();
  };
  #abort(): void {
    this.#clearPress();
    const { corner, grab } = this.#seen;
    if (corner || grab) this.#session.cancel();
  }
  #clearPress(): void {
    const id = this.#press?.id;
    const canvas = this.#renderer.domElement;
    if (id !== undefined && canvas.hasPointerCapture?.(id)) canvas.releasePointerCapture?.(id);
    this.#press = null;
    this.#controls.enabled = true;
  }

  #keep<T extends { dispose(): void }>(o: T): T {
    this.#kept.push(o);
    return o;
  }
  #clearScale(): void {
    disposeScaleSprites(this.#ground, this.#scaleSprites);
    this.#scaleSprites = [];
  }
  #listen<K extends keyof HTMLElementEventMap>(
    el: HTMLElement,
    type: K,
    handler: (e: HTMLElementEventMap[K]) => void,
  ): void {
    el.addEventListener(type, handler);
    this.#cleanup.push(() => el.removeEventListener(type, handler));
  }
}

export function writeZoneCells(
  data: Uint8Array,
  size: Pick<Vec3, "x" | "z">,
  min: Vec3,
  layer: number,
  zones: readonly { kind: number; box: Box }[],
): void {
  for (let z = 0; z < size.z; z++) {
    for (let x = 0; x < size.x; x++) data[(z * size.x + x) * 4 + 1] = 0;
  }
  for (const zone of zones) {
    const { box } = zone;
    if (layer < box.min.y || layer >= box.min.y + box.size.y) continue;
    const x0 = Math.max(min.x, box.min.x);
    const x1 = Math.min(min.x + size.x, box.min.x + box.size.x);
    const z0 = Math.max(min.z, box.min.z);
    const z1 = Math.min(min.z + size.z, box.min.z + box.size.z);
    for (let z = z0; z < z1; z++) {
      for (let x = x0; x < x1; x++) {
        const at = ((z - min.z) * size.x + (x - min.x)) * 4 + 1;
        if (data[at] === 0) data[at] = zone.kind;
      }
    }
  }
}

function disposeScaleSprites(parent: Group, sprites: readonly Sprite[]): void {
  for (const sprite of sprites) {
    parent.remove(sprite);
    sprite.material.map?.dispose();
    sprite.material.dispose();
  }
}

const ONE = vec(1, 1, 1);
const SCRATCH = new Matrix4();
const STYLE = {
  plan: new Color(FRAME.plan, 0, 0),
  confirmed: new Color(FRAME.confirmed, 0, 0),
  selected: new Color(FRAME.selected, 0, 0),
};

/** 角在原点的单位立方体，每面带法线。 */
function unitBox(): BufferGeometry {
  return new BoxGeometry(1, 1, 1).translate(0.5, 0.5, 0.5);
}

function textSprite(text: string, color: Color): Sprite {
  const canvas = document.createElement("canvas");
  canvas.width = 128;
  canvas.height = 64;
  const context = canvas.getContext("2d")!;
  context.font = "500 40px system-ui, sans-serif";
  context.textAlign = "center";
  context.textBaseline = "middle";
  context.fillStyle = `#${color.getHexString()}`;
  context.fillText(text, 64, 34);
  const map = new CanvasTexture(canvas);
  map.colorSpace = SRGBColorSpace;
  const sprite = new Sprite(new SpriteMaterial({ map, depthWrite: false }));
  sprite.scale.set(1.8, 0.9, 1);
  return sprite;
}

function pieceColor(piece: Piece, look: Appearance): Color {
  const paint = piece.paint?.find((p) => p.color !== undefined)?.color;
  const color = paint === undefined ? look.color.clone() : new Color(paint);
  // 相邻同色方块略有深浅，成片铺设时仍能看出单格。
  const { x, y, z } = piece.at;
  return color.multiplyScalar(0.96 + (((x * 7 + z * 13 + y * 5) % 8) / 7) * 0.08);
}
