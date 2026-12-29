import { type PointerEvent, useEffect, useMemo, useRef } from "react";
import type { EditorSession } from "../core";
import type { IslandView } from "../render/IslandView";
import { landReach, paintPlan, paintTerrain } from "./mapImage";
import { useSession } from "./useSession";

interface Props {
  session: EditorSession;
  view: IslandView | null;
  onVisit: (x: number, z: number) => void;
}

/** 圆形小地图，方位随镜头转动，上方就是正在看的方向。点哪里就去哪里。 */
export function MiniMap({ session, view, onVisit }: Props) {
  const plan = useSession(session, (s) => s.plan);
  const plot = useSession(session, (s) => s.plot);
  const revision = useSession(session, (s) => s.revision);
  const disc = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const azimuth = useRef(0);
  const { terrain } = plan;
  const base = useMemo(() => paintTerrain(terrain), [terrain]);
  const reach = useMemo(() => landReach(terrain) * 1.06, [terrain]);

  useEffect(
    () =>
      view?.watchAzimuth((angle) => {
        azimuth.current = angle;
        disc.current?.style.setProperty("--pl-azimuth", `${angle}rad`);
      }),
    [view],
  );
  useEffect(() => {
    // 连续放置时每帧最多画一次。
    const request = requestAnimationFrame(() => {
      const context = canvas.current?.getContext("2d");
      if (!context) return;
      context.putImageData(new ImageData(paintPlan(base, plan), base.width, base.height), 0, 0);
    });
    return () => cancelAnimationFrame(request);
  }, [base, plan, revision]);

  const go = (e: PointerEvent<HTMLDivElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    const scale = (reach * 2) / r.width;
    const [dx, dy] = [
      (e.clientX - r.left - r.width / 2) * scale,
      (e.clientY - r.top - r.height / 2) * scale,
    ];
    const [c, s] = [Math.cos(azimuth.current), Math.sin(azimuth.current)];
    const { min, size } = plan.bounds;
    const x = min.x + size.x / 2 + dx * c + dy * s;
    const z = min.z + size.z / 2 + dy * c - dx * s;
    onVisit(x, z);
  };

  const share = (cells: number) => `${(cells / (reach * 2)) * 100}%`;
  const { min, size } = plan.bounds;
  return (
    <div
      className="pl-face pl-minimap"
      title="点一下，去那里建造"
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        go(e);
      }}
      onPointerMove={(e) => {
        if (e.buttons & 1) go(e);
      }}
    >
      <div className="pl-minimap-disc" ref={disc}>
        <canvas
          ref={canvas}
          width={size.x}
          height={size.z}
          style={{ width: share(size.x), height: share(size.z) }}
        />
        {plot && (
          <i
            style={{
              left: share(plot.x - min.x - size.x / 2 + reach),
              top: share(plot.z - min.z - size.z / 2 + reach),
              width: share(plot.width),
              height: share(plot.depth),
            }}
          />
        )}
      </div>
    </div>
  );
}
