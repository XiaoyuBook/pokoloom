import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { RefObject } from "react";
import type { CaptureController } from "../api";

/** 超过这么久没有新画面，就不能再当作实时画面。 */
const STALE_MS = 1000;
const REFRESH_MS = 250;
const RETRY_MS = 500;
/** 后端说正常，页面却这么久没能显示出任何画面，就要说明。 */
const LOADING_MS = 3000;

export interface Meter {
  /** 画过至少一帧。 */
  readonly drawn: boolean;
  readonly fresh: boolean;
  /** 一直没能显示出第一帧。 */
  readonly blank: boolean;
  /** 最近一次解码或绘制失败。 */
  readonly failed: boolean;
  readonly fps: number;
  /** 最近一秒里，相邻两帧到达的最长间隔。 */
  readonly gap: number;
}
const BLANK: Meter = { drawn: false, fresh: false, blank: false, failed: false, fps: 0, gap: 0 };

interface Options {
  readonly generation: number;
  readonly capturing: boolean;
  /** 后端说正在收到画面。 */
  readonly receiving: boolean;
  /** 画布缩小显示的比例，只取需要的清晰度。 */
  readonly scale: number;
}

/**
 * 逐帧取画面：画完一帧才取下一帧，处理不过来时自然跳过中间的帧。
 * 页面不可见或组件卸载后不再请求，后端随之停止编码。
 */
export function useFrames(
  capture: CaptureController,
  canvas: RefObject<HTMLCanvasElement | null>,
  { generation, capturing, receiving, scale }: Options,
): Meter {
  const [meter, setMeter] = useState(BLANK);
  const visible = useVisible();
  const zoom = useRef(scale);
  zoom.current = scale;
  /** 后端从什么时候起一直说正常。打开设备和等首帧的时间不能算进来。 */
  const receivingSince = useRef<number | null>(null);
  useEffect(() => {
    receivingSince.current = receiving && visible ? performance.now() : null;
  }, [receiving, visible, generation]);

  // 换来源后，旧来源的画面不能留着。
  useEffect(() => {
    setMeter(BLANK);
    const element = canvas.current;
    element?.getContext("2d")?.clearRect(0, 0, element.width, element.height);
  }, [canvas, generation]);

  useEffect(() => {
    if (!capturing || !visible) {
      setMeter((old) => ({ ...old, fresh: false }));
      return;
    }
    let alive = true;
    let after = 0;
    /** 最新画面不会比这更早采集，本页的时钟。从请求发出时算起，因为不知道路上用了多久。 */
    let takenAt = -Infinity;
    let drawFailed = false;
    const arrivals: number[] = [];

    const pull = async () => {
      while (alive) {
        const asked = performance.now();
        try {
          const width = (canvas.current?.clientWidth ?? 0) * zoom.current;
          const frame = await capture.frame(generation, after, Math.round(width * devicePixelRatio));
          if (!alive) return;
          if (!frame || frame.seq <= after) {
            // 后端正常时会等一会儿才答复没有新画面；立刻答复说明还没准备好。
            if (performance.now() - asked < REFRESH_MS / 5) await wait(REFRESH_MS / 2);
            continue;
          }
          const arrived = performance.now();
          const picture = await createImageBitmap(frame.jpeg);
          let drew = false;
          try {
            const element = canvas.current;
            if (alive && element) {
              const context = element.getContext("2d");
              if (!context) throw new Error("2D 画布上下文不可用");
              if (element.width !== frame.width) element.width = frame.width;
              if (element.height !== frame.height) element.height = frame.height;
              context.drawImage(picture, 0, 0);
              drew = true;
            }
          } finally {
            picture.close();
          }
          if (drew) {
            drawFailed = false;
            after = frame.seq;
            takenAt = asked - frame.age;
            arrivals.push(arrived);
          }
        } catch (error) {
          drawFailed = true;
          console.error("没能取得画面", error);
          await wait(RETRY_MS);
        }
      }
    };
    void pull();

    // 新鲜程度由页面自己判断，后端或传输卡住时也能发现。
    const timer = setInterval(() => {
      const now = performance.now();
      const since = receivingSince.current;
      while (arrivals.length > 1 && arrivals[1]! < now - 1000) arrivals.shift();
      const gaps = arrivals.slice(1).map((at, index) => at - arrivals[index]!);
      const span = arrivals.length > 1 ? arrivals.at(-1)! - arrivals[0]! : 0;
      setMeter((old) => {
        const next: Meter = {
          drawn: old.drawn || takenAt > -Infinity,
          fresh: now - takenAt < STALE_MS,
          blank: takenAt === -Infinity && since !== null && now - since >= LOADING_MS,
          failed: drawFailed,
          fps: span > 0 ? Math.round((gaps.length * 1000) / span) : 0,
          gap: Math.round(Math.max(0, ...gaps)),
        };
        const same = (Object.keys(next) as (keyof Meter)[]).every((key) => next[key] === old[key]);
        return same ? old : next;
      });
    }, REFRESH_MS);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [capture, canvas, generation, capturing, visible]);
  return meter;
}

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

function useVisible(): boolean {
  return useSyncExternalStore(
    (changed) => {
      document.addEventListener("visibilitychange", changed);
      return () => document.removeEventListener("visibilitychange", changed);
    },
    () => !document.hidden,
  );
}
