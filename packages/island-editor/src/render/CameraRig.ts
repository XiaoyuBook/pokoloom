import { PerspectiveCamera, Spherical, Vector3 } from "three";

/** 镜头姿态：看向哪里、离多远、从哪个角度看。 */
export interface Pose {
  readonly target: Vector3;
  readonly radius: number;
  /** 0 为正上方俯视。 */
  readonly polar: number;
  readonly azimuth: number;
}
/** 界面面板遮住的边缘，单位为像素。取景时避开它们。 */
export interface Insets {
  readonly left: number;
  readonly right: number;
  readonly top: number;
  readonly bottom: number;
}
/** 看向的点能移动的范围，以及远近。 */
export interface Reach {
  readonly min: Vector3;
  readonly max: Vector3;
  readonly near: number;
  readonly far: number;
}

const FOV = 32;
const POLAR = { min: 1e-3, max: Math.PI * 0.47 };
/** 跟随输入的快慢，越大越紧。 */
const FOLLOW = 15;
const FAR = 6000;

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
const ease = (t: number) => (t < 0.5 ? 4 * t * t * t : 1 - (2 - 2 * t) ** 3 / 2);

/** 环绕镜头。输入只改目标姿态，画面再平滑地跟上去。 */
export class CameraRig {
  readonly camera = new PerspectiveCamera(FOV, 1, 0.5, FAR);
  #now: Pose = { target: new Vector3(), radius: 100, polar: 0.9, azimuth: 0.6 };
  #goal: Pose = this.#now;
  #flight: { readonly from: Pose; readonly start: number; readonly length: number } | null = null;
  #insets: Insets = { left: 0, right: 0, top: 0, bottom: 0 };
  #offset = { x: 0, y: 0 };
  #size = { width: 1, height: 1 };
  #touched = false;
  reach: Reach = {
    min: new Vector3(-1e4, -1e4, -1e4),
    max: new Vector3(1e4, 1e4, 1e4),
    near: 4,
    far: 2000,
  };
  /** 镜头所在位置的地面高度，用来避免钻进山里。 */
  groundAt: (x: number, z: number) => number = () => -Infinity;

  get pose(): Pose {
    return this.#goal;
  }
  get flying(): boolean {
    return this.#flight !== null;
  }
  /** 画面此刻的方位。 */
  get azimuth(): number {
    return this.#now.azimuth;
  }
  /** 取景之后又手动转动、平移或缩放过。 */
  get touched(): boolean {
    return this.#touched;
  }

  resize(width: number, height: number): void {
    this.#size = { width, height };
    this.camera.aspect = width / height;
    this.#frame();
  }
  setInsets(insets: Insets): void {
    this.#insets = insets;
  }

  /**
   * 从某个角度刚好看全 `points` 的姿态，避开被面板遮住的边缘。
   * `ground` 是环绕中心所在的高度。
   */
  fit(
    points: readonly Vector3[],
    ground: number,
    polar: number,
    azimuth: number,
    slack = 1.06,
  ): Pose {
    const { width, height } = this.#size;
    const { left, right, top, bottom } = this.#insets;
    const tan = Math.tan((FOV * Math.PI) / 360) / slack;
    // 画面中心已经挪到空白区域的中央，所以只看空白区域有多大。
    const tanX = (Math.max(120, width - left - right) / height) * tan;
    const tanY = (Math.max(120, height - top - bottom) / height) * tan;
    const tilt = Math.max(POLAR.min, polar);
    const back = new Vector3().setFromSpherical(new Spherical(1, tilt, azimuth));
    const side = new Vector3(Math.cos(azimuth), 0, -Math.sin(azimuth));
    const up = back.clone().cross(side);
    // 每个点都要落在视锥的四个侧面以内，由此得出镜头的位置。
    const span = { x0: Infinity, x1: -Infinity, y0: Infinity, y1: -Infinity };
    for (const p of points) {
      const [a, b, c] = [p.dot(side), p.dot(up), p.dot(back)];
      span.x0 = Math.min(span.x0, a - c * tanX);
      span.x1 = Math.max(span.x1, a + c * tanX);
      span.y0 = Math.min(span.y0, b - c * tanY);
      span.y1 = Math.max(span.y1, b + c * tanY);
    }
    const eye = side
      .multiplyScalar((span.x0 + span.x1) / 2)
      .addScaledVector(up, (span.y0 + span.y1) / 2)
      .addScaledVector(back, Math.max((span.x1 - span.x0) / tanX, (span.y1 - span.y0) / tanY) / 2);
    const radius = Math.max(1, (eye.y - ground) / back.y);
    return { target: eye.addScaledVector(back, -radius), radius, polar, azimuth };
  }

  /** 立刻到位。 */
  jump(pose: Pose): void {
    this.#flight = null;
    this.#touched = false;
    this.#goal = this.#now = pose;
    this.#offset = this.#center();
    this.#frame();
  }
  /** 飞过去，方位走较短的一侧。 */
  fly(pose: Pose, now: number, length = 0.95): void {
    const turn = pose.azimuth - this.#now.azimuth;
    const azimuth = this.#now.azimuth + Math.atan2(Math.sin(turn), Math.cos(turn));
    this.#touched = false;
    this.#goal = { ...pose, azimuth };
    this.#flight = { from: this.#now, start: now, length };
  }

  rotate(azimuth: number, polar: number): void {
    this.#take();
    this.#aim({ azimuth: this.#goal.azimuth + azimuth, polar: this.#goal.polar + polar });
  }
  /** 按画面上的像素平移，手指下的地面跟着走。 */
  pan(dx: number, dy: number): void {
    this.#take();
    const { radius, azimuth, polar, target } = this.#goal;
    const unit = (2 * radius * Math.tan((FOV * Math.PI) / 360)) / this.#size.height;
    const [c, s] = [Math.cos(azimuth), Math.sin(azimuth)];
    // 俯角越小，竖直方向的一个像素对应的地面越长。
    const depth = dy / Math.max(0.35, Math.cos(polar));
    this.#aim({
      target: target
        .clone()
        .add(new Vector3((-dx * c - depth * s) * unit, 0, (dx * s - depth * c) * unit)),
    });
  }
  /** 拉近（小于 1）或拉远。给出 `anchor` 时，它在画面上的位置不变。 */
  zoom(factor: number, anchor?: Vector3): void {
    this.#take();
    const { target, radius } = this.#goal;
    const next = clamp(radius * factor, this.reach.near, this.reach.far);
    const ratio = next / radius;
    this.#aim({
      radius: next,
      ...(anchor && { target: anchor.clone().lerp(target, ratio) }),
    });
  }

  /** 镜头自己的位置（目标姿态下）。 */
  get eye(): Vector3 {
    const { target, radius, polar, azimuth } = this.#goal;
    return new Vector3().setFromSpherical(new Spherical(radius, Math.max(POLAR.min, polar), azimuth)).add(target);
  }
  /** 镜头看出去的方向（单位向量）。 */
  get sight(): Vector3 {
    const { polar, azimuth } = this.#goal;
    return new Vector3().setFromSpherical(new Spherical(1, Math.max(POLAR.min, polar), azimuth)).negate();
  }

  // ---- 飞行：镜头自己当“人”，站着不动转头，朝哪看往哪飞。飞行时不做缓动，手一动画面就到位。 ----

  /** 站在原地转头：镜头的位置不变，看的方向变。 */
  turnHead(azimuth: number, polar: number): void {
    this.#take();
    const eye = this.eye;
    const { radius } = this.#goal;
    const next = {
      azimuth: this.#goal.azimuth + azimuth,
      polar: clamp(this.#goal.polar + polar, POLAR.min, POLAR.max),
    };
    const back = new Vector3().setFromSpherical(new Spherical(radius, next.polar, next.azimuth));
    this.#place({ ...next, radius, target: eye.sub(back) });
  }
  /**
   * 飞：`forward` 沿视线方向，`side` 水平向右，`up` 竖直向上，单位为格。
   * 镜头不出范围、不钻进地里（离地至少 2 格）。
   */
  flyBy(forward: number, side: number, up: number): void {
    this.#take();
    const { azimuth } = this.#goal;
    const before = this.eye;
    const eye = before
      .clone()
      .addScaledVector(this.sight, forward)
      .add(new Vector3(Math.cos(azimuth) * side, up, -Math.sin(azimuth) * side));
    const { min, max } = this.reach;
    eye.x = clamp(eye.x, min.x, max.x);
    eye.z = clamp(eye.z, min.z, max.z);
    eye.y = clamp(eye.y, Math.max(min.y, this.groundAt(eye.x, eye.z) + 2), Math.max(max.y, before.y));
    this.#place({ ...this.#goal, target: this.#goal.target.clone().add(eye.sub(before)) });
  }
  /**
   * 飞完落回环绕：镜头的位置和朝向一点不变，只换环绕的中心。
   * `hit` 是视线上指到的点（离镜头的距离），有就绕着它转；没有就在视线上找一个不出范围的点。
   */
  land(hit: number | null): void {
    const eye = this.eye;
    const sight = this.sight;
    const { min, max, near, far } = this.reach;
    let radius = hit ?? this.#goal.radius;
    if (hit === null) {
      // 视线上离镜头多远就出了范围（或到了范围的底）。
      for (const k of ["x", "y", "z"] as const) {
        if (Math.abs(sight[k]) < 1e-6) continue;
        const edge = ((sight[k] > 0 ? max[k] : min[k]) - eye[k]) / sight[k];
        if (edge > 0) radius = Math.min(radius, edge);
      }
    }
    radius = clamp(radius, near, far);
    this.#touched = true;
    this.#place({ ...this.#goal, radius, target: eye.addScaledVector(sight, radius) });
  }
  #place(pose: Pose): void {
    this.#touched = true;
    this.#goal = this.#now = pose;
    this.#frame();
  }

  /** 把环绕的中心（连同高度）挪到 `point`，角度不变；离得比 `within` 远就顺便拉近。平滑地过去。 */
  focus(point: Vector3, within: number): void {
    this.#take();
    this.#aim({ target: point.clone(), radius: Math.min(this.#goal.radius, Math.max(this.reach.near, within)) });
  }
  /** 按画面上的像素竖直升降环绕的中心：往上拖就升高。 */
  lift(dy: number): void {
    const unit = (2 * this.#goal.radius * Math.tan((FOV * Math.PI) / 360)) / this.#size.height;
    this.raise(-dy * unit / Math.max(0.35, Math.sin(this.#goal.polar)));
  }
  /** 环绕的中心升高或降低这么多格，镜头跟着上下。返回实际动了多少（到了范围的顶或底就停）。 */
  raise(dy: number): number {
    this.#take();
    const { target } = this.#goal;
    const to = clamp(target.y + dy, this.reach.min.y, this.reach.max.y);
    if (to !== target.y) this.#aim({ target: new Vector3(target.x, to, target.z) });
    return to - target.y;
  }
  /** 把环绕的中心平滑挪到这个高度（按层放时换层用），水平位置不动。飞行途中不管。 */
  level(y: number): void {
    if (this.#flight) return;
    const { target } = this.#goal;
    const to = clamp(y, this.reach.min.y, this.reach.max.y);
    if (Math.abs(target.y - to) < 0.01) return;
    this.#goal = { ...this.#goal, target: new Vector3(target.x, to, target.z) };
  }

  /** 推进一帧。返回画面是否还在动。 */
  update(now: number, dt: number): boolean {
    const goal = this.#goal;
    let t = 1;
    if (this.#flight) {
      const { from, start, length } = this.#flight;
      t = clamp((now - start) / length, 0, 1);
      this.#now = mix(from, goal, ease(t));
      if (t === 1) this.#flight = null;
    } else {
      this.#now = settled(this.#now, goal) ? goal : mix(this.#now, goal, 1 - Math.exp(-FOLLOW * dt));
    }
    const center = this.#center();
    const shift = 1 - Math.exp(-9 * dt);
    this.#offset = {
      x: this.#offset.x + (center.x - this.#offset.x) * shift,
      y: this.#offset.y + (center.y - this.#offset.y) * shift,
    };
    const drifting = Math.abs(center.x - this.#offset.x) + Math.abs(center.y - this.#offset.y) > 0.5;
    if (!drifting) this.#offset = center;
    this.#frame();
    return t < 1 || drifting || this.#now !== goal;
  }

  /** 输入打断飞行，从当前画面接着走。 */
  #take(): void {
    if (!this.#flight) return;
    this.#flight = null;
    this.#goal = this.#now;
  }
  #aim(change: Partial<Pose>): void {
    this.#touched = true;
    const next = { ...this.#goal, ...change };
    this.#goal = {
      ...next,
      target: next.target.clone().clamp(this.reach.min, this.reach.max),
      polar: clamp(next.polar, POLAR.min, POLAR.max),
    };
  }

  #center(): { x: number; y: number } {
    const { left, right, top, bottom } = this.#insets;
    return { x: (left - right) / 2, y: (top - bottom) / 2 };
  }
  #frame(): void {
    const { camera } = this;
    const { target, radius, polar, azimuth } = this.#now;
    const { width, height } = this.#size;
    camera.setViewOffset(width, height, -this.#offset.x, -this.#offset.y, width, height);
    camera.position
      .setFromSpherical(new Spherical(radius, Math.max(POLAR.min, polar), azimuth))
      .add(target);
    camera.position.y = Math.max(
      camera.position.y,
      this.groundAt(camera.position.x, camera.position.z) + 2,
    );
    camera.near = Math.max(0.2, radius * 0.02);
    camera.lookAt(target);
    camera.updateProjectionMatrix();
    camera.updateMatrixWorld();
  }
}

function mix(a: Pose, b: Pose, t: number): Pose {
  return {
    target: a.target.clone().lerp(b.target, t),
    // 按比例缩放，远近变化看起来才均匀。
    radius: a.radius * (b.radius / a.radius) ** t,
    polar: a.polar + (b.polar - a.polar) * t,
    azimuth: a.azimuth + (b.azimuth - a.azimuth) * t,
  };
}

function settled(a: Pose, b: Pose): boolean {
  return (
    a.target.distanceTo(b.target) < b.radius * 2e-4 &&
    Math.abs(a.radius / b.radius - 1) < 2e-4 &&
    Math.abs(a.polar - b.polar) + Math.abs(a.azimuth - b.azimuth) < 2e-4
  );
}
