import {
  AmbientLight,
  Color,
  DirectionalLight,
  HemisphereLight,
  NeutralToneMapping,
  PCFShadowMap,
  Raycaster,
  Scene,
  Vector2,
  Vector3,
  WebGLRenderer,
} from "three";
import {
  type Aim,
  type Change,
  type EditorSession,
  type Piece,
  type Plot,
  type SessionState,
  UP,
  type Vec3,
  aimAt,
  inBounds,
  plotAround,
  raycastCells,
  same,
  standingOn,
  vec,
} from "../core";
import { type Insets, CameraRig, type Pose } from "./CameraRig";
import { Gestures } from "./Gestures";
import { LayerPlane } from "./LayerPlane";
import { Looks } from "./Looks";
import { FRAME, MARK } from "./materials";
import { Overlay } from "./Overlay";
import type { AssetPack } from "./packLoader";
import { Pieces } from "./Pieces";
import { Pins, type Taken } from "./Pins";
import { Portraits } from "./Portraits";
import { Quality, isSoftware } from "./Quality";
import { Skins } from "./Skins";
import { Title } from "./Title";
import { SUN, World } from "./world/World";
import { nearest } from "./world/lamps";
import { Daylight } from "./world/light";
import { POP_SECONDS, propMaterial } from "./world/propMaterial";
import { createStage } from "./world/stage";
import { paintTiles } from "./world/tiles";

/** 镜头连续移动的方向，按住对应的键期间一直有效。 */
export type Drive = "forward" | "back" | "left" | "right" | "turnLeft" | "turnRight";

const HOME = { polar: 0.86, azimuth: 0.62 };
const PLOT_POLAR = 0.88;
/** 俯瞰时放大到这个比例就进入地块，建造时缩小到这个倍数就回到俯瞰。 */
const ENTER_AT = 0.45;
const LEAVE_AT = 2.1;
/** 环境动画的帧间隔。没有操作这么久之后停下来，单位为秒。 */
const AMBIENT_STEP = 1 / 31;
/** 缩成小图时画得慢一些。 */
const SMALL_STEP = 1 / 12;
const REST_AFTER = 45;
/** 取景时四角上方留出的高度，放得下一层楼。 */
const HEADROOM = 5;
/** 一张阴影图最多照顾多大的范围（半径，格）。 */
const SHADOW_REACH = 130;
/** 画面里的物件达到此数量时改为 12 面方块，降回滞回阈值以下再恢复圆角倒角。 */
const SIMPLE_AT = 2000;
const DETAIL_AT = 1600;
/** 镜头拉远到当前地块取景距离的该倍数时改为 12 面方块（滞回防止临界抖动）。 */
const FAR_SCALE = 1.4;
const NEAR_SCALE = 1.2;

/** 一块地的起伏，坐标相对规划的最小角。 */
interface Relief {
  readonly plot: Plot;
  /** 地面上的点，加上四角留出的高度。全都看得到，整块地就看得到。 */
  readonly points: readonly Vector3[];
  /** 地面的平均高度，镜头绕着这个高度转。 */
  readonly level: number;
}

/** Three.js 画面。读取会话状态并把指针操作交回会话，自身不保存计划。 */
export class IslandView {
  /** 物件的缩略图，与画面里的样子一致。 */
  readonly portraits: Portraits;
  readonly #session: EditorSession;
  readonly #host: HTMLElement;
  readonly #renderer: WebGLRenderer;
  readonly #quality: Quality;
  readonly #scene = new Scene();
  readonly #rig = new CameraRig();
  readonly #light = new Daylight();
  readonly #sun = new DirectionalLight();
  readonly #sky = new HemisphereLight();
  readonly #around = new AmbientLight();
  readonly #stage = createStage(this.#light);
  readonly #tiles = paintTiles();
  readonly #skins: Skins;
  readonly #ghost = { tone: { value: new Color(MARK.danger) }, blocked: { value: 0 } };
  readonly #prop;
  readonly #ghostProp;
  readonly #looks: Looks;
  readonly #overlay: Overlay;
  readonly #pieces: Pieces;
  readonly #plane = new LayerPlane();
  readonly #pins = new Pins();
  readonly #title = new Title(this.#stage);
  #insets: Insets = { left: 0, right: 0, top: 0, bottom: 0 };
  #green = true;
  readonly #gestures: Gestures;
  readonly #raycaster = new Raycaster();
  readonly #cleanup: (() => void)[] = [];
  readonly #calm = matchMedia("(prefers-reduced-motion: reduce)");

  #world!: World;
  #seen: SessionState;
  #size = { width: 1, height: 1 };
  /** 显示时缩小到多少。 */
  #scale = 1;
  /** 俯瞰和当前地块刚好看全时的距离。 */
  #homeRadius = 1;
  #plotRadius = 1;
  /** 云退开、地块以外淡化的程度。 */
  #near = 0;
  /** 是不是夜里，画面随后慢慢变过去。 */
  #dark = false;
  /** 灯有增减，或者镜头挪远了，要重新挑哪些灯照亮周围。 */
  #lampsStale = true;
  #lampsFrom = new Vector3();
  /** 最近一次自动取景的角度。面板或窗口大小变化后按它重新取景。 */
  #composed: { readonly polar: number; readonly azimuth: number } | null = null;
  /** 岛的外轮廓，取景用。 */
  #outline: readonly Vector3[] = [];
  /** 最近一次量过的地块。 */
  #relief: Relief | null = null;
  readonly #watchers = new Set<(azimuth: number) => void>();
  #pointer: { x: number; y: number } | null = null;
  #pointerMoved = false;
  /** 指针上一次定下的光标。键盘移动过光标后，镜头转动不再把它拉回指针处。 */
  #pointed: Vec3 | null = null;
  #visiting: Plot | null = null;
  #hinted: Plot | null = null;
  readonly #driving = new Set<Drive>();
  #crowded = true;

  #disposed = false;
  #request = 0;
  #urgent = false;
  /** 动画还没播完，上一帧自己要了这一帧。 */
  #rolling = false;
  #last = 0;
  #touched = 0;
  /** 刚放下的物件弹完的时刻。 */
  #settledAt = 0;

  constructor(host: HTMLElement, session: EditorSession) {
    this.#host = host;
    this.#session = session;
    this.#seen = session.state;
    this.#renderer = new WebGLRenderer({ antialias: true, powerPreference: "high-performance" });
    this.#quality = new Quality(isSoftware(this.#renderer));
    this.#renderer.toneMapping = NeutralToneMapping;
    this.#renderer.shadowMap.enabled = true;
    this.#renderer.shadowMap.type = PCFShadowMap;
    this.#renderer.shadowMap.autoUpdate = false;
    const canvas = this.#renderer.domElement;
    canvas.className = "pl-island-canvas";
    host.append(canvas);

    const gl = this.#renderer.getContext() as WebGL2RenderingContext;
    this.#skins = new Skins(gl.getParameter(gl.MAX_ARRAY_TEXTURE_LAYERS));
    const textures = { tiles: { value: this.#tiles }, skins: this.#skins.texture };
    this.#prop = propMaterial(this.#stage, textures);
    this.#ghostProp = propMaterial(this.#stage, textures, this.#ghost);
    this.#looks = new Looks(
      {
        stage: this.#stage,
        skins: this.#skins,
        prop: this.#prop,
        ghostProp: this.#ghostProp,
        ghost: this.#ghost,
      },
      (changed) => {
        if (this.#pieces.relook(changed, this.#seen.plan)) this.#shadowsChanged();
        this.portraits.refresh(changed);
        this.#overlay.update(this.#seen);
        this.invalidate();
      },
    );
    this.portraits = new Portraits(this.#looks, this.#stage, this.invalidate);
    this.#overlay = new Overlay(this.#looks, this.#ghost);
    this.#pieces = new Pieces(this.#looks, this.#overlay.frames, (piece) => this.#style(piece));

    // 直接引用，昼夜变化时跟着变。
    this.#sun.color = this.#light.color.sun;
    this.#sky.color = this.#light.color.above;
    this.#sky.groundColor = this.#light.color.below;
    this.#around.color = this.#light.color.around;
    this.#shine(0);
    this.#sun.castShadow = true;
    this.#sun.shadow.bias = -0.0006;
    this.#sun.shadow.normalBias = 0.05;
    this.#scene.add(
      this.#sun,
      this.#sun.target,
      this.#sky,
      this.#around,
      this.#pieces.group,
      this.#overlay.group,
      this.#plane.mesh,
    );
    this.#rig.groundAt = (x, z) =>
      this.#world.terrain.height(Math.floor(x), Math.floor(z));

    this.#gestures = new Gestures(
      canvas,
      session,
      this.#rig,
      {
        aim: (x, y, ignore) => this.#aim(x, y, ignore),
        onPlane: (x, y, axis, level, fixed) => this.#onPlane(x, y, axis, level, fixed),
        spot: (x, y) => this.#spot(x, y),
        anchor: (x, y) => this.#anchor(x, y),
      },
      {
        hover: (at) => {
          this.#pointer = at;
          this.#pointerMoved = true;
          this.invalidate();
        },
        zoomed: (factor, anchor) => this.#zoomed(factor, anchor),
        visit: (x, y) => this.#visit(x, y),
        invalidate: this.invalidate,
      },
    );

    const resize = new ResizeObserver(() => this.#resize());
    resize.observe(host);
    const listen = (target: EventTarget, type: string, handler: () => void) => {
      target.addEventListener(type, handler);
      this.#cleanup.push(() => target.removeEventListener(type, handler));
    };
    listen(document, "visibilitychange", () => {
      this.#driving.clear();
      if (!document.hidden) this.invalidate();
    });
    listen(window, "blur", () => this.#driving.clear());
    listen(this.#calm, "change", () => this.#applyQuality());
    listen(canvas, "webglcontextrestored", () => this.#shadowsChanged());
    this.#cleanup.push(
      () => resize.disconnect(),
      session.subscribe(() => this.#sync()),
      session.onPlanChange((change) => this.#onPlan(change)),
    );

    this.#applyQuality();
    this.#rebuild();
    this.#resize();
  }

  /** 之后迟到的调用都不起作用，例如界面随后才取消对地名的指向。 */
  dispose(): void {
    this.#disposed = true;
    cancelAnimationFrame(this.#request);
    for (const undo of this.#cleanup) undo();
    this.#gestures.dispose();
    this.portraits.dispose();
    this.#pieces.clear();
    this.#overlay.dispose();
    this.#plane.dispose();
    this.#title.dispose();
    this.#looks.dispose();
    this.#world.dispose();
    for (const o of [this.#prop, this.#ghostProp, this.#tiles, this.#skins, this.#sun]) o.dispose();
    this.#renderer.dispose();
    // 不等垃圾回收。来回切换页面时，关掉的画面不会一直占着显存。
    this.#renderer.forceContextLoss();
    this.#renderer.domElement.remove();
  }

  /** 更换素材包只重建外观，不接触计划。 */
  setPack(pack: AssetPack | null): void {
    if (this.#disposed) return;
    this.#pieces.clear();
    this.#overlay.clear();
    this.#looks.use(pack);
    this.portraits.refresh();
    this.#resetPieces();
    this.#overlay.update(this.#seen);
  }
  /** 界面面板遮住的边缘。取景时避开。 */
  setInsets(insets: Insets): void {
    this.#insets = insets;
    this.#pins.touch();
    this.#rig.setInsets(insets);
    // 第一帧之前直接到位，之后平滑地让开。
    this.#recompose(this.#last === 0 || undefined);
  }
  /** 岛上的草木是示意的，嫌挡视线时可以不显示。 */
  setGreenery(shown: boolean): void {
    this.#green = this.#world.green = shown;
    this.#shadowsChanged();
  }
  /** 夜里灯和窗户亮起来。第一帧之前直接到位，之后慢慢天黑或天亮。 */
  setNight(night: boolean): void {
    this.#dark = night;
    if (this.#last === 0) this.#shine(night ? 1 : 0);
    this.invalidate();
  }
  #shine(night: number): void {
    this.#stage.night.value = night;
    this.#light.blend(night);
    const { power } = this.#light;
    this.#sun.intensity = power.sun;
    this.#sky.intensity = power.sky;
    this.#around.intensity = power.around;
  }
  /** 俯瞰时印在海面上的大字。 */
  setTitle(name: string): void {
    this.#title.draw(name, this.#size, this.#renderer.getPixelRatio(), this.#font());
    this.invalidate();
  }
  /** 大字的右边和下边到哪里，单位为像素。旁边的说明从这里排起。 */
  watchTitle(listener: (edge: { readonly right: number; readonly bottom: number }) => void): () => void {
    return this.#title.watch(listener);
  }
  /** 整个画面被缩小显示时的比例，1 为原样。构图不变，画的像素和帧数跟着减下来。 */
  setScale(scale: number): void {
    if (scale === this.#scale) return;
    this.#scale = scale;
    // 画布变小以后，指针的位置对不上原来的格子，接着拖会放到没经过的地方。
    this.#gestures.cancel();
    this.#applyQuality();
    // 换清晰度会清空画布。立刻补一帧，不等下一次绘制，中间就不会空白一下。
    this.#renderer.render(this.#scene, this.#rig.camera);
  }
  #font(): string {
    return getComputedStyle(this.#host).fontFamily || "sans-serif";
  }
  /**
   * 把网页元素钉在三维位置上，坐标是规划里的，可以有小数。
   * 给了 `toward` 的是箭头，从头一处指向那里；`at` 可以给几处，用第一个没被挡住的。其余见 {@link Pins}。
   */
  pin(element: HTMLElement, at: Vec3 | readonly Vec3[], toward?: Vec3, weight = 0): () => void {
    const { min } = this.#seen.plan.bounds;
    const local = (p: Vec3) => new Vector3(p.x - min.x, p.y - min.y, p.z - min.z);
    const spots = ("x" in at ? [at] : at).map(local);
    const unpin = this.#pins.add(element, spots, toward ? local(toward).sub(spots[0]!) : null, weight);
    this.invalidate();
    return () => {
      unpin();
      this.invalidate();
    };
  }
  /** 画面上的这一块有别的东西，地名和箭头要避开。返回的函数用来取消。 */
  keepClear(taken: Taken): () => void {
    const free = this.#pins.keepClear(taken);
    this.invalidate();
    return () => {
      free();
      this.invalidate();
    };
  }
  /** 镜头方位变化时调用，开始时先调用一次。 */
  watchAzimuth(listener: (azimuth: number) => void): () => void {
    this.#watchers.add(listener);
    listener(this.#rig.azimuth);
    return () => this.#watchers.delete(listener);
  }
  /** 俯瞰时框出 (x, z) 处的地块，指着地名时用。返回的函数用来取消。 */
  hint(x: number, z: number): () => void {
    const plot = plotAround(this.#seen.plan.bounds, x, z);
    const show = (hinted: Plot | null) => {
      this.#hinted = hinted;
      this.#pointerMoved = true;
      this.invalidate();
    };
    show(plot);
    return () => {
      if (this.#hinted === plot) show(null);
    };
  }

  // ---- 镜头 ----

  resetCamera(): void {
    this.#compose(HOME.polar, HOME.azimuth);
  }
  topView(): void {
    this.#compose(0, Math.round(this.#rig.pose.azimuth / (Math.PI / 2)) * (Math.PI / 2));
  }
  orbit(azimuth: number, polar: number): void {
    this.#rig.rotate(azimuth, polar);
    this.invalidate();
  }
  zoom(factor: number): void {
    this.#rig.zoom(factor);
    this.#zoomed(factor, this.#rig.pose.target);
    this.invalidate();
  }
  /** 按住方向键期间连续移动镜头。 */
  drive(direction: Drive, on: boolean): void {
    if (on) this.#driving.add(direction);
    else this.#driving.delete(direction);
    this.invalidate();
  }
  /** 屏幕“向右、向下”最接近的网格方向，用于方向键。 */
  screenAxes(): { right: Vec3; down: Vec3 } {
    const quarter = (Math.round(this.#rig.pose.azimuth / (Math.PI / 2)) * Math.PI) / 2;
    const [c, s] = [Math.round(Math.cos(quarter)), Math.round(Math.sin(quarter))];
    return { right: vec(c + 0, 0, -s + 0), down: vec(s + 0, 0, c + 0) };
  }

  /** 当前该看的范围刚好看全的姿态：俯瞰时是整座岛，建造时是地块。 */
  #pose(polar: number, azimuth: number): Pose {
    const { plot } = this.#seen;
    if (!plot) {
      return this.#rig.fit(this.#outline, this.#world.terrain.sea + 2, polar, azimuth, 1.04);
    }
    const { points, level } = this.#survey(plot);
    return this.#rig.fit(points, level, polar, azimuth);
  }
  #survey(plot: Plot): Relief {
    if (this.#relief?.plot === plot) return this.#relief;
    const { min, size } = this.#seen.plan.bounds;
    const { terrain } = this.#world;
    const [x0, z0] = [plot.x - min.x, plot.z - min.z];
    const [x1, z1] = [x0 + plot.width, z0 + plot.depth];
    const points: Vector3[] = [];
    let total = 0;
    for (let z = z0; z < z1; z++) {
      for (let x = x0; x < x1; x++) {
        const y = terrain.standing(x, z);
        total += y;
        for (const cx of [x, x + 1]) {
          for (const cz of [z, z + 1]) {
            points.push(new Vector3(cx, y, cz));
            if ((cx === x0 || cx === x1) && (cz === z0 || cz === z1)) {
              points.push(new Vector3(cx, Math.min(size.y, y + HEADROOM), cz));
            }
          }
        }
      }
    }
    return (this.#relief = { plot, points, level: total / (plot.width * plot.depth) });
  }
  /** 岛的外轮廓：各个方向上最远的陆地，加上山顶。 */
  #coast(): Vector3[] {
    const { terrain } = this.#world;
    const { width, depth } = terrain;
    const far = Array.from({ length: 24 }, (_, i) => {
      const a = (i / 24) * Math.PI * 2;
      return { dx: Math.cos(a), dz: Math.sin(a), reach: -Infinity, at: new Vector3() };
    });
    const summit = new Vector3();
    for (let z = 0; z < depth; z++) {
      for (let x = 0; x < width; x++) {
        const y = terrain.height(x, z);
        if (y < terrain.sea) continue;
        if (y > summit.y) summit.set(x + 0.5, y, z + 0.5);
        for (const f of far) {
          const reach = x * f.dx + z * f.dz;
          if (reach > f.reach) Object.assign(f, { reach, at: f.at.set(x + 0.5, y, z + 0.5) });
        }
      }
    }
    return [...far.map((f) => f.at), summit];
  }
  /**
   * 从附近几个方位里挑一个，看得清地块、不被山挡住。
   * 现在的方位能看清 `enough`（满分 1）就不换；一旦换方位，尽量挑能看清八成以上的角度。
   */
  #openAzimuth(plot: Plot, polar: number, azimuth: number, enough: number): number {
    const { min, size } = this.#seen.plan.bounds;
    const { terrain } = this.#world;
    const [x0, z0] = [plot.x - min.x, plot.z - min.z];
    const spots: { readonly at: Vector3; readonly wet: boolean }[] = [];
    for (let dz = 0; dz < plot.depth; dz++) {
      for (let dx = 0; dx < plot.width; dx++) {
        // 棋盘格覆盖地块每一行每一列，避免海岸和山坡台阶在稀疏网格上漏检。
        if ((dx + dz) % 2 !== 0) continue;
        const [x, z] = [x0 + dx, z0 + dz];
        const at = new Vector3(x + 0.5, terrain.standing(x, z) + 0.05, z + 0.5);
        spots.push({ at, wet: terrain.waterAt(x, z) > terrain.height(x, z) });
      }
    }
    // 水面到处看得见，不能抵作陆地看得清。
    const land = spots.filter((s) => !s.wet);
    const goals = land.length > 0 ? land : spots;
    const seen = (turn: number) => {
      const { target, radius } = this.#pose(polar, azimuth + turn);
      const eye = new Vector3().setFromSphericalCoords(radius, polar, azimuth + turn).add(target);
      const clear = goals.filter(
        ({ at }) =>
          !raycastCells(at, eye.clone().sub(at), size, (x, y, z) => terrain.solid(x, y, z) || undefined),
      );
      return clear.length / goals.length;
    };
    let best = { turn: 0, clear: -1 };
    for (const turn of [0, 0.7, -0.7, 1.4, -1.4, 2.2, -2.2, Math.PI]) {
      const clear = seen(turn);
      if (clear > best.clear) best = { turn, clear };
      if (clear >= (turn === 0 ? enough : Math.max(enough, 0.8))) break;
    }
    return azimuth + best.turn;
  }

  #go(pose: Pose, jump = this.#calm.matches): void {
    if (jump) this.#rig.jump(pose);
    else this.#rig.fly(pose, this.#clock());
    this.invalidate();
  }
  #compose(polar: number, azimuth: number, jump?: boolean): void {
    const pose = this.#pose(polar, azimuth);
    this.#composed = { polar, azimuth };
    // 有山的地块，换个角度看，刚好看全的距离会差很多。缩小多少才离开，从这次取景的远近算起。
    if (this.#seen.plot) this.#plotRadius = pose.radius;
    this.#limit();
    this.#go(pose, jump);
  }
  /** 面板或窗口大小变了：没有手动动过镜头的话，按原来的角度重新取景。 */
  #recompose(jump?: boolean): void {
    this.#gauge();
    if (this.#composed && !this.#rig.touched) {
      this.#compose(this.#composed.polar, this.#composed.azimuth, jump);
    } else this.#limit();
    this.invalidate();
  }
  /** 量出俯瞰和当前地块刚好看全时的距离，缩放到多近、多远据此决定。 */
  #gauge(): void {
    if (this.#session.hasOverview) {
      this.#homeRadius = this.#rig.fit(this.#outline, 0, HOME.polar, HOME.azimuth, 1.04).radius;
    }
    if (this.#seen.plot) {
      this.#plotRadius = this.#pose(PLOT_POLAR, this.#rig.pose.azimuth).radius;
    }
  }
  #limit(): void {
    const { plot, plan } = this.#seen;
    const { min, size } = plan.bounds;
    const margin = 10;
    this.#rig.reach = plot
      ? {
          min: new Vector3(plot.x - min.x - margin, 0, plot.z - min.z - margin),
          max: new Vector3(
            plot.x - min.x + plot.width + margin,
            size.y,
            plot.z - min.z + plot.depth + margin,
          ),
          near: 7,
          far: this.#plotRadius * (LEAVE_AT + 0.4),
        }
      : {
          min: new Vector3(0, 0, 0),
          max: new Vector3(size.x, size.y / 2, size.z),
          near: this.#homeRadius * ENTER_AT * 0.8,
          far: this.#homeRadius * 1.7,
        };
  }

  #zoomed(factor: number, anchor: Vector3): void {
    const session = this.#session;
    if (!session.hasOverview) return;
    const { radius } = this.#rig.pose;
    const { min } = this.#seen.plan.bounds;
    if (!this.#seen.plot && factor < 1 && radius < this.#homeRadius * ENTER_AT) {
      session.enterPlot(anchor.x + min.x, anchor.z + min.z);
    } else if (this.#seen.plot && factor > 1 && radius > this.#plotRadius * LEAVE_AT) {
      session.leavePlot();
    }
  }
  #visit(x: number, y: number): void {
    const cell = this.#aim(x, y)?.solid;
    if (cell) this.#session.enterPlot(cell.x + 0.5, cell.z + 0.5);
  }

  // ---- 画面循环 ----

  readonly invalidate = (): void => {
    if (this.#disposed) return;
    this.#urgent = true;
    this.#request ||= requestAnimationFrame(this.#tick);
  };
  /** 单调递增的时间，单位为秒。 */
  #clock(): number {
    return performance.now() / 1000;
  }

  readonly #tick = (): void => {
    this.#request = 0;
    const now = this.#clock();
    const gap = now - this.#last;
    const urgent = this.#urgent;
    if (!urgent && gap < (this.#scale < 1 ? SMALL_STEP : AMBIENT_STEP)) {
      this.#request = requestAnimationFrame(this.#tick);
      return;
    }
    this.#urgent = false;
    this.#last = now;
    if (urgent) this.#touched = now;
    // 只量动画自己接着画的帧。等下一次操作等了多久，与画得快慢无关。
    if (this.#rolling && this.#quality.note(gap)) this.#applyQuality();

    // 停了一阵之后的第一帧，按正常的帧间隔算，动画不会跳过去。画得慢的机器照实推进，不会越慢越拖。
    const dt = gap <= 0.25 ? gap : this.#rolling ? 0.25 : 1 / 60;
    const driven = this.#steer(dt);
    const flying = this.#rig.update(now, dt);
    if (flying) {
      this.#followSun();
      for (const watch of this.#watchers) watch(this.#rig.azimuth);
    }
    this.#syncDetail();
    if ((flying || this.#pointerMoved) && !this.#gestures.busy) this.#hover();
    const easing = this.#ease(dt);
    const { clock, time } = this.#stage;
    clock.value = now;
    if (this.#lively) time.value += dt;
    this.#world.update(time.value, this.#near);
    if (this.#crowded) this.#clearRoom();
    if (this.#stage.night.value > 0) this.#lightLamps();

    this.portraits.draw(this.#renderer);
    this.#renderer.render(this.#scene, this.#rig.camera);
    if (flying || this.#pins.stale) {
      this.#pins.place(this.#rig.camera, this.#size.width, this.#size.height, this.#insets);
    }
    this.#rolling = flying || driven || easing || now < this.#settledAt;
    if (this.#rolling) this.invalidate();
    else if (this.#lively && now - this.#touched < REST_AFTER && !document.hidden) {
      this.#request ||= requestAnimationFrame(this.#tick);
    }
  };
  get #lively(): boolean {
    return this.#quality.tier.lively && !this.#calm.matches;
  }

  /** 逐渐过渡的画面参数。返回是否还没到位。 */
  #ease(dt: number): boolean {
    const { plot, snap, plan } = this.#seen;
    const { focus, grid, frameOn, plot: rect } = this.#stage;
    const step = this.#calm.matches ? 1 : 1 - Math.exp(-7 * dt);
    let moving = false;
    const toward = (now: number, goal: number, speed = step) => {
      if (Math.abs(goal - now) < 0.004) return goal;
      moving = true;
      return now + (goal - now) * speed;
    };
    const wide = this.#session.hasOverview;
    if (plot) {
      const [x, z] = [plot.x - plan.bounds.min.x, plot.z - plan.bounds.min.z];
      const goal = [x, z, x + plot.width, z + plot.depth] as const;
      if (focus.value < 0.05) rect.value.set(...goal);
      else {
        const v = rect.value;
        v.set(
          toward(v.x, goal[0]),
          toward(v.y, goal[1]),
          toward(v.z, goal[2]),
          toward(v.w, goal[3]),
        );
      }
    }
    focus.value = toward(focus.value, plot && wide ? 1 : 0);
    grid.value = toward(grid.value, plot && snap === "surface" ? 1 : 0);
    this.#near = toward(this.#near, plot ? 1 : 0);
    this.#stage.inkOn.value = toward(this.#stage.inkOn.value, plot ? 0 : 1, step * 0.6);
    frameOn.value = toward(frameOn.value, this.#visiting ? 1 : 0, Math.min(1, step * 2.2));
    const night = toward(this.#stage.night.value, this.#dark ? 1 : 0, this.#calm.matches ? 1 : step * 0.5);
    if (night !== this.#stage.night.value) this.#shine(night);
    return moving;
  }
  #steer(dt: number): boolean {
    const on = (d: Drive) => Number(this.#driving.has(d));
    if (this.#driving.size === 0) return false;
    const speed = 780 * dt;
    const [x, y] = [on("right") - on("left"), on("back") - on("forward")];
    if (x || y) this.#rig.pan(-x * speed, -y * speed);
    const turn = on("turnRight") - on("turnLeft");
    if (turn) this.#rig.rotate(turn * 1.7 * dt, 0);
    return true;
  }

  #applyQuality(): void {
    const { ratio, shadows } = this.#quality.tier;
    const density = Math.min(devicePixelRatio, ratio) * this.#scale;
    if (density !== this.#renderer.getPixelRatio()) {
      this.#renderer.setPixelRatio(density);
      this.#title.redraw(this.#size, density, this.#font());
    }
    const { shadow } = this.#sun;
    if (shadow.mapSize.x !== shadows) {
      shadow.mapSize.set(shadows, shadows);
      shadow.map?.dispose();
      shadow.map = null;
      this.#renderer.shadowMap.needsUpdate = true;
    }
    this.#stage.breeze.value = this.#lively ? 1 : 0;
    this.#syncDetail();
    this.invalidate();
  }
  #wantSimple(count = this.#pieces.size): boolean {
    if (!this.#quality.tier.bevel) return true;
    const was = this.#looks.simple;
    if (count >= (was ? DETAIL_AT : SIMPLE_AT)) return true;
    if (this.#seen.plot === null) return true;
    // 首次拿到画布尺寸并完成取景之前，#plotRadius 还是占位值，不按距离提前降级。
    if (this.#size.width <= 1) return false;
    return this.#rig.pose.radius >= this.#plotRadius * (was ? NEAR_SCALE : FAR_SCALE);
  }
  #syncDetail(count = this.#pieces.size): void {
    if (!this.#looks.setSimple(this.#wantSimple(count))) return;
    this.#overlay.clear();
    this.#resetPieces();
    this.#overlay.update(this.#seen);
  }
  #resize(): void {
    const { clientWidth: width, clientHeight: height } = this.#host;
    if (width === 0 || height === 0) return;
    const first = this.#size.width === 1;
    this.#size = { width, height };
    this.#renderer.setSize(width, height, false);
    this.#title.redraw(this.#size, this.#renderer.getPixelRatio(), this.#font());
    this.#rig.resize(width, height);
    // 第一次有了尺寸才能取景。
    if (first) this.#settle();
    else this.#recompose(true);
  }

  /** 大规划的阴影跟着镜头走，小规划一次照全。 */
  #followSun(): void {
    const { width, depth } = this.#world.terrain;
    const reach = Math.hypot(width, depth) / 2;
    const center = new Vector3(width / 2, 0, depth / 2);
    if (reach > SHADOW_REACH) {
      const { target } = this.#rig.pose;
      center.set(Math.round(target.x / 16) * 16, 0, Math.round(target.z / 16) * 16);
    }
    if (center.equals(this.#sun.target.position)) return;
    const span = Math.min(reach, SHADOW_REACH) + 3;
    this.#sun.target.position.copy(center);
    this.#sun.position.copy(center).addScaledVector(SUN, span * 2 + 60);
    const { camera } = this.#sun.shadow;
    Object.assign(camera, { left: -span, right: span, top: span, bottom: -span, near: 1 });
    camera.far = span * 4 + 120;
    camera.updateProjectionMatrix();
    this.#shadowsChanged();
  }
  /** 物件有增减时都会经过这里。 */
  #shadowsChanged(): void {
    this.#lampsStale = true;
    this.#renderer.shadowMap.needsUpdate = true;
    this.invalidate();
  }

  /** 灯多的时候只点亮镜头附近的，镜头挪远了再换一批。 */
  #lightLamps(): void {
    const { target } = this.#rig.pose;
    if (!this.#lampsStale && target.distanceTo(this.#lampsFrom) < 6) return;
    this.#lampsStale = false;
    this.#lampsFrom.copy(target);
    const { lamps, lampCount } = this.#stage;
    lampCount.value = nearest(this.#pieces.lamps.values(), target, lamps.value);
  }

  // ---- 状态同步 ----

  #sync(): void {
    const was = this.#seen;
    const now = this.#session.state;
    this.#seen = now;
    if (now.plan !== was.plan) return; // 随后的计划事件会整体重建。
    const changed = (...keys: (keyof SessionState)[]) => keys.some((k) => now[k] !== was[k]);
    if (changed("layer", "view")) this.#syncVisible();
    if (changed("plot")) this.#travel(was.plot);
    if (changed("site")) {
      for (const id of this.#pieces.ids) this.#pieces.restyle(id, now.plan);
    } else if (changed("selection")) {
      for (const id of was.selection) {
        if (!now.selection.has(id)) this.#pieces.restyle(id, now.plan);
      }
      for (const id of now.selection) {
        if (!was.selection.has(id)) this.#pieces.restyle(id, now.plan);
      }
    }
    if (changed("preview", "cursor", "tool", "selection", "corner")) this.#overlay.update(now);
    if (changed("plot", "layer", "snap", "site")) this.#plane.update(now);
    // 换了工具或放置方式，同一个位置指着的格会变。
    if (changed("tool", "snap", "view", "revision")) this.#pointerMoved = true;
    this.invalidate();
  }

  #onPlan(change: Change | null): void {
    if (!change) return this.#rebuild();
    const { plan } = this.#seen;
    const now = this.#clock();
    for (const p of change.removed) this.#pieces.hide(p.id);
    for (const p of change.added) {
      if (this.#session.visible(p)) this.#pieces.show(p, plan, now);
    }
    if (change.added.length > 0) this.#settledAt = now + POP_SECONDS;
    this.#syncDetail();
    this.#crowded = true;
    this.#shadowsChanged();
  }

  /** 整份计划换了。 */
  #rebuild(): void {
    this.#seen = this.#session.state;
    const { terrain } = this.#seen.plan;
    if (this.#world?.terrain !== terrain) {
      if (this.#world) {
        this.#scene.remove(this.#world.group);
        this.#world.dispose();
      }
      this.#world = new World(terrain, this.#stage, this.#light, this.#tiles, this.#prop);
      this.#world.green = this.#green;
      this.#scene.add(this.#world.group);
      this.#outline = this.#coast();
    }
    this.#settle();
    // 整份计划替换后不继承旧计划的滞回状态，按新计划重新评估是否简化。
    this.#looks.setSimple(false);
    const { plan, view, layer } = this.#seen;
    const cut = view === "all" ? null : layer - plan.bounds.min.y + 1;
    this.#stage.ceiling.value = cut ?? 1e4;
    this.#world.cut(cut);
    this.#resetPieces();
    this.#overlay.update(this.#seen);
    this.#plane.update(this.#seen);
  }
  /** 直接到位，不飞过去。 */
  #settle(): void {
    this.#gauge();
    this.#compose(HOME.polar, HOME.azimuth, true);
    this.#followSun();
    this.#pins.touch();
    for (const watch of this.#watchers) watch(this.#rig.azimuth);
  }
  #travel(from: Plot | null): void {
    const { plot } = this.#seen;
    const { azimuth } = this.#rig.pose;
    this.#visiting = this.#hinted = null;
    if (!plot) return this.#compose(HOME.polar, azimuth);
    const beside =
      from &&
      Math.abs(plot.x - from.x) < plot.width &&
      Math.abs(plot.z - from.z) < plot.depth;
    if (!beside) {
      // 从别的地块跳过来时尽量不转方位，免得认不清方向；但挡住四成以上陆地时仍换方位。
      const open = this.#openAzimuth(plot, PLOT_POLAR, azimuth, from ? 0.6 : 0.8);
      return this.#compose(PLOT_POLAR, open);
    }
    if (this.#composed && !this.#rig.touched) {
      return this.#compose(this.#composed.polar, this.#composed.azimuth);
    }
    // 手动调过镜头：角度和远近不变，跟着地势平移过去。
    const { target, ...rest } = this.#rig.pose;
    const rise = this.#survey(plot).level - this.#survey(from).level;
    const shift = new Vector3(plot.x - from.x, rise, plot.z - from.z);
    this.#composed = null;
    this.#gauge();
    this.#limit();
    this.#go({ ...rest, target: target.clone().add(shift) });
  }

  #resetPieces(): void {
    this.#pieces.clear();
    const { plan } = this.#seen;
    const visible: Piece[] = [];
    for (const piece of plan.pieces.values()) {
      if (this.#session.visible(piece)) visible.push(piece);
    }
    if (this.#looks.setSimple(this.#wantSimple(visible.length))) {
      this.#overlay.clear();
    }
    for (const piece of visible) this.#pieces.show(piece, plan);
    this.#crowded = true;
    this.#shadowsChanged();
  }
  #syncVisible(): void {
    const { plan, view, layer } = this.#seen;
    const cut = view === "all" ? null : layer - plan.bounds.min.y + 1;
    this.#stage.ceiling.value = cut ?? 1e4;
    this.#world.cut(cut);
    for (const piece of plan.pieces.values()) {
      const visible = this.#session.visible(piece);
      if (visible === this.#pieces.has(piece.id)) continue;
      if (visible) this.#pieces.show(piece, plan);
      else this.#pieces.hide(piece.id);
    }
    this.#syncDetail();
    this.#crowded = true;
    this.#shadowsChanged();
  }
  /** 物件占了位置的草木让开；切掉的高处也不留草木。 */
  #clearRoom(): void {
    this.#crowded = false;
    const { plan } = this.#seen;
    const { min } = plan.bounds;
    const ceiling = this.#stage.ceiling.value;
    const changed = this.#world.makeRoom(
      (x, y, z) => y >= ceiling || !!plan.pieceAt(vec(x + min.x, y + min.y, z + min.z)),
    );
    if (changed) this.#renderer.shadowMap.needsUpdate = true;
  }

  /** 计划用虚线框，只在有现场核对结果、需要区分时才画。 */
  #style(piece: Piece): Color | null {
    const { selection, site, plan } = this.#seen;
    if (selection.has(piece.id)) return FRAME.selected;
    if (!site) return null;
    return site.confirmed(plan.boxOf(piece)) ? FRAME.confirmed : FRAME.plan;
  }

  // ---- 指着哪里 ----

  #ray(x: number, y: number): { origin: Vector3; direction: Vector3 } {
    const { width, height } = this.#size;
    this.#raycaster.setFromCamera(
      new Vector2((x / width) * 2 - 1, 1 - (y / height) * 2),
      this.#rig.camera,
    );
    return this.#raycaster.ray;
  }
  #aim(x: number, y: number, ignore?: ReadonlySet<number>): Aim | null {
    const { origin, direction } = this.#ray(x, y);
    return aimAt(
      this.#seen.plan,
      origin,
      direction,
      (piece) => !ignore?.has(piece.id) && this.#session.visible(piece),
      this.#stage.ceiling.value,
    );
  }
  #onPlane(x: number, y: number, axis: "x" | "y" | "z", level: number, fixed: number): Vec3 | null {
    const { origin, direction } = this.#ray(x, y);
    const { min } = this.#seen.plan.bounds;
    const t = (level - min[axis] - origin[axis]) / direction[axis];
    if (!(t > 0) || !Number.isFinite(t)) return null;
    const at = direction.clone().multiplyScalar(t).add(origin);
    const cell = vec(
      Math.floor(at.x) + min.x,
      Math.floor(at.y) + min.y,
      Math.floor(at.z) + min.z,
    );
    return { ...cell, [axis]: fixed };
  }
  #spot(x: number, y: number): { cell: Vec3; face: Vec3 } | null {
    const { tool, snap, layer, plan } = this.#seen;
    if (snap === "layer" && (tool === "place" || tool === "area")) {
      const cell = this.#onPlane(x, y, "y", layer, layer);
      return cell && inBounds(plan, cell) ? { cell, face: UP } : null;
    }
    const hit = this.#aim(x, y);
    if (!hit) return null;
    const onto = hit.piece && (tool === "select" || tool === "erase");
    return { cell: onto ? hit.solid : hit.free, face: hit.face };
  }
  #anchor(x: number, y: number): Vector3 {
    const { min } = this.#seen.plan.bounds;
    const hit = this.#aim(x, y);
    if (hit) {
      return new Vector3(
        hit.solid.x - min.x + 0.5,
        hit.solid.y - min.y + 1,
        hit.solid.z - min.z + 0.5,
      );
    }
    const { origin, direction } = this.#ray(x, y);
    const t = (this.#world.terrain.sea - origin.y) / direction.y;
    const { target, radius } = this.#rig.pose;
    // 指着天空或很远的海面时，绕画面中心缩放。
    if (!(t > 0) || t > radius * 3) return target.clone();
    return direction.clone().multiplyScalar(t).add(origin);
  }

  #hover(): void {
    const moved = this.#pointerMoved;
    this.#pointerMoved = false;
    const { cursor, plot, plan } = this.#seen;
    const at = this.#pointer;
    if (!plot) {
      const cell = at && !this.#rig.flying ? this.#aim(at.x, at.y)?.solid : null;
      this.#visiting = cell
        ? plotAround(plan.bounds, cell.x + 0.5, cell.z + 0.5)
        : this.#hinted;
      if (this.#visiting) {
        const { x, z, width, depth } = this.#visiting;
        const { min } = plan.bounds;
        this.#stage.frame.value.set(x - min.x, z - min.z, x - min.x + width, z - min.z + depth);
      }
      return;
    }
    // 键盘移动过光标之后，指针没动就不去抢。
    const mine = cursor === null || (this.#pointed !== null && same(cursor, this.#pointed));
    if (!moved && !mine) return;
    const spot = at && this.#spot(at.x, at.y);
    this.#session.hover(spot?.cell ?? null, spot?.face ?? UP);
    this.#pointed = this.#session.state.cursor;
  }

  /** 规划坐标里这一列的地面或屋顶高度，用来摆放标签。 */
  surfaceAt(x: number, z: number): number {
    const { plan } = this.#seen;
    return standingOn(plan, x, z) ?? plan.bounds.min.y + plan.bounds.size.y;
  }
}
