import type { Box, Lead, StageLayout } from "./layout";
import { other } from "./layout";

/**
 * 互换、贴上和收起小图时的动画。只管路上的样子：最终位置已经写在样式里，不播也不影响使用，
 * 急停和票签都不在动画里。
 */

const still = () =>
  typeof Element.prototype.animate !== "function" || matchMedia("(prefers-reduced-motion: reduce)").matches;

/** 以纸的中心为准，把一张画面放到某处：中心在 (x, y)，转 `turn` 度，缩到 `scale`。 */
type Pose = (x: number, y: number, turn: number, scale: number) => string;

function poseOf(card: Box, paper: Box, scale: number): Pose {
  const cx = (paper.x + paper.width / 2 - card.x) / scale;
  const cy = (paper.y + paper.height / 2 - card.y) / scale;
  const n = (value: number) => value.toFixed(3);
  return (x, y, turn, zoom) =>
    `translate(${n(x)}px, ${n(y)}px) rotate(${turn}deg) scale(${zoom}) translate(${n(-cx)}px, ${n(-cy)}px)`;
}
const center = ({ x, y, width, height }: Box) => [x + width / 2, y + height / 2] as const;

/** 贴下去的那几帧：先斜着落下，碰到纸面，再回弹一点。`from` 之前由调用者安排。 */
function landing(pose: Pose, paper: Box, scale: number, from: number, hit: number): Keyframe[] {
  const [x, y] = center(paper);
  return [
    { transform: pose(x - 26, y + 24, -7, scale * 1.5), opacity: 0, offset: from, easing: "cubic-bezier(.6,0,1,.7)" },
    { opacity: 1, offset: from + (hit - from) * 0.4 },
    { transform: pose(x, y, 1.6, scale * 0.955), offset: hit, easing: "cubic-bezier(.2,.8,.4,1)" },
    { transform: pose(x, y, -0.7, scale * 1.025), offset: hit + (1 - hit) * 0.45, easing: "ease-in-out" },
    { transform: pose(x, y, 0, scale), opacity: 1, offset: 1 },
  ];
}

const SVG = "http://www.w3.org/2000/svg";
/** 贴住的一瞬间，四周弹出几道短线。 */
function knock(stage: HTMLElement, paper: Box): void {
  const [x, y] = center(paper);
  const lines = Array.from({ length: 14 }, (_, i) => {
    const angle = (i / 14) * Math.PI * 2 + 0.2;
    const [cos, sin] = [Math.cos(angle), Math.sin(angle)];
    const reach = 1 / Math.max(Math.abs(cos) / (paper.width / 2 + 7), Math.abs(sin) / (paper.height / 2 + 7));
    return `M${cos * reach} ${sin * reach}L${cos * (reach + 13)} ${sin * (reach + 13)}`;
  });
  const svg = document.createElementNS(SVG, "svg");
  svg.classList.add("pl-app-knock");
  svg.style.left = `${x}px`;
  svg.style.top = `${y}px`;
  svg.append(document.createElementNS(SVG, "path"));
  svg.firstElementChild!.setAttribute("d", lines.join(""));
  stage.append(svg);
  svg
    .animate([{ opacity: 1, transform: "scale(.94)" }, { opacity: 1, offset: 0.4 }, { opacity: 0, transform: "scale(1.1)" }], {
      duration: 280,
      easing: "ease-out",
    })
    .finished.catch(() => {})
    .then(() => svg.remove());
}

/** 播完或被打断都会收拾干净。返回打断用的函数。 */
function run(animations: Animation[], done: () => void, impact?: () => void, hitAt = 0): () => void {
  const timer = impact && setTimeout(impact, hitAt);
  Promise.all(animations.map((animation) => animation.finished)).then(done, () => {});
  return () => {
    clearTimeout(timer);
    for (const animation of animations) animation.cancel();
  };
}

// 一天要换很多次，看得清是哪张换到哪里就够了，不能让人等。
const RISE_MS = 270;
const FALL_MS = 260;
const SWAP_MS = RISE_MS + FALL_MS;

/**
 * 前一半时间，被点的那张从小图长到铺满；后一半，原来的主角作为小图贴下来。
 * `before`、`after` 是互换前后的排版，`lead` 是新的主角。还没有画面时只有岛这一张。
 */
export function playSwap(
  stage: HTMLElement,
  cards: Readonly<Partial<Record<Lead, HTMLElement | null>>>,
  lead: Lead,
  before: StageLayout,
  after: StageLayout,
  done: () => void,
): () => void {
  if (still()) {
    done();
    return () => {};
  }
  const animations: Animation[] = [];
  // 小图的白边比铺满时的宽，还印着说明：长大时淡出，露出下面铺满用的那层；贴下来的那张正好相反。
  const fade = (card: HTMLElement, frames: Keyframe[]) => {
    const stamp = card.querySelector("[data-stamp]");
    if (stamp) animations.push(stamp.animate(frames, { duration: SWAP_MS }));
  };

  const rising = cards[lead];
  if (rising) {
    const scale = before.scales[lead];
    const pose = poseOf(before.card, before.paper, scale);
    const full = after.full[lead];
    const [fromX, fromY] = center(before.paper);
    // 铺满时纸的中心在哪里：小图上纸和画面的相对位置，按比例放大。
    const toX = full.x + (fromX - before.card.x) / scale;
    const toY = full.y + (fromY - before.card.y) / scale;
    animations.push(
      rising.animate(
        [
          { transform: pose(fromX, fromY, 0, scale), zIndex: 4, easing: "ease-out" },
          { transform: pose(fromX - 4, fromY + 4, -2, scale * 1.08), zIndex: 4, offset: 0.16, easing: "cubic-bezier(.55,0,.15,1)" },
          { transform: pose(toX, toY, 0, 1), zIndex: 4 },
        ],
        { duration: RISE_MS },
      ),
    );
    fade(rising, [{ opacity: 1 }, { opacity: 1, offset: 0.2 }, { opacity: 0, offset: 0.4 }, { opacity: 0 }]);
  }

  const id = other(lead);
  const falling = cards[id];
  if (!falling) return run(animations, done);
  // 没有画面长出来盖住它时，不用等，直接贴。
  const delay = rising ? RISE_MS : 0;
  const start = delay / (delay + FALL_MS);
  const hit = start + (1 - start) * 0.6;
  const { x, y } = after.full[id];
  const wide = { transform: `translate(${x}px, ${y}px)`, opacity: 1, zIndex: 1 };
  const land = landing(poseOf(after.card, after.paper, after.scales[id]), after.paper, after.scales[id], start, hit);
  animations.push(
    falling.animate(
      [...(delay > 0 ? [{ ...wide, offset: 0 }, { ...wide, offset: start }] : []), ...land.map((frame) => ({ ...frame, zIndex: 5 }))],
      { duration: delay + FALL_MS },
    ),
  );
  if (delay > 0) fade(falling, [{ opacity: 0 }, { opacity: 0, offset: start }, { opacity: 1, offset: start }, { opacity: 1 }]);
  return run(animations, done, () => knock(stage, after.paper), (delay + FALL_MS) * hit);
}

const PASTE_MS = 380;
/** 画面第一次出现，贴到留好的位置上。 */
export function playPaste(stage: HTMLElement, card: HTMLElement, layout: StageLayout, scale: number): () => void {
  if (still()) return () => {};
  const hit = 0.6;
  const pose = poseOf(layout.card, layout.paper, scale);
  const pasted = card.animate(landing(pose, layout.paper, scale, 0, hit), { duration: PASTE_MS });
  return run([pasted], () => {}, () => knock(stage, layout.paper), PASTE_MS * hit);
}

/** 小图收到窗口边上，或拿出来。`offset` 是原来的位置比现在靠右多少。 */
export function playSlide(card: HTMLElement, offset: number): void {
  if (still()) return;
  card.animate([{ translate: `${offset}px 0` }, { translate: "0 0" }], { duration: 200, easing: "cubic-bezier(.3,.9,.4,1)" });
}
