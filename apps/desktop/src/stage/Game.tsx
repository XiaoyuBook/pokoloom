import { Numeral, Unmarked, Waves, Wordmark } from "@pokoloom/island-editor/paper";
import { useEffect, useId, useRef, useSyncExternalStore } from "react";
import { isCapturing } from "../api";
import type { CaptureController, CaptureView } from "../api";
import { issueMessage } from "../messages";
import { Card, useStage } from "./Stage";
import { useFrames } from "./useFrames";
import type { Meter } from "./useFrames";

/** 单击铺满的画面时做什么，`hint` 写在画面下方。 */
interface PictureClick {
  readonly hint: string;
  readonly run: () => void;
}

interface Props {
  capture: CaptureController;
  click: PictureClick | null;
  onConnect: () => void;
}

/** 主机画面。没有采集时，是一个等着贴邮票的空位。 */
export function Game({ capture, click, onConnect }: Props) {
  const { view } = useSyncExternalStore(capture.subscribe, capture.getState);
  // 停止后不留旧画面。出错时留着，压暗并说明。
  if (isCapturing(view) || view.phase === "failed") return <Picture capture={capture} view={view} click={click} />;
  return <Blank onConnect={onConnect} />;
}

function Picture({ capture, view, click }: { capture: CaptureController; view: CaptureView; click: PictureClick | null }) {
  const { lead, layout } = useStage();
  const small = lead !== "game";
  const canvas = useRef<HTMLCanvasElement>(null);
  const capturing = isCapturing(view);
  const meter = useFrames(capture, canvas, {
    generation: view.generation,
    capturing,
    receiving: view.phase === "live",
    scale: small ? layout.scales.game : 1,
  });
  const live = view.phase === "live" && meter.fresh;

  // 票签上也写着画面的情况，不能只听后端的。
  const watched =
    view.phase !== "live" ? null : live ? "fresh" : meter.drawn || meter.blank || meter.failed ? "stale" : null;
  useEffect(() => {
    capture.report(watched);
    return () => capture.report(null);
  }, [capture, watched]);

  const { fps, gap } = meter;
  useEffect(() => capture.measure(live ? { fps, gap } : null), [capture, live, fps, gap]);
  useEffect(() => () => capture.measure(null), [capture]);

  const cover = describeCover(view, live, meter);
  // 画过又停下来的，底下还是那张旧画面。
  const old = cover !== null && meter.drawn;
  const act = small ? null : click;
  return (
    <Card
      id="game"
      name="游戏画面"
      value={
        live && (
          <p>
            <Numeral size={fps > 99 ? 20 : 26}>{fps}</Numeral>
            <small>帧/秒</small>
          </p>
        )
      }
      mark={
        <span className="pl-app-card-waves" data-still={!live || undefined}>
          <Waves />
        </span>
      }
      cover={
        <>
          {view.source === "testPattern" && <p className="pl-app-card-tag">测试画面，不是主机画面</p>}
          {old && <Void />}
          <div
            className="pl-app-card-word"
            data-old={old || undefined}
            style={small ? undefined : { right: layout.shade }}
            role="status"
          >
            {cover && (
              <p>
                <strong>{cover.title}</strong>
                {/* 大画面上一句一行，放不下才在句子里换行。 */}
                {cover.detail.split(/(?<=。)/).map((sentence) => (
                  <span key={sentence}>{sentence}</span>
                ))}
              </p>
            )}
          </div>
        </>
      }
    >
      <canvas
        ref={canvas}
        role="img"
        aria-label="主机画面"
        data-stale={cover !== null || undefined}
        data-click={act !== null || undefined}
        onClick={act?.run}
      />
    </Card>
  );
}

function describeCover(view: CaptureView, live: boolean, meter: Meter): { title: string; detail: string } | null {
  if (view.phase === "failed") {
    const { title, fix } = issueMessage(view.error ?? "capture_internal");
    return { title, detail: fix };
  }
  if (view.phase === "opening") return { title: "正在打开", detail: "最多需要几秒。" };
  if (view.phase === "waiting") return { title: "等待第一帧画面", detail: "来源已打开，还没有收到画面。" };
  if (live) return null;
  if (meter.drawn) {
    return {
      title: "画面已停",
      detail: "这是旧画面，不是主机现在的样子。先不要继续操作，确认主机和 OBS 是否正常。",
    };
  }
  if (view.phase === "stalled") {
    return { title: "一直没有收到画面", detail: "确认主机已开机。采集卡被其他程序占用时，改用 OBS 窗口。" };
  }
  if (meter.blank) {
    return {
      title: "画面没能显示出来",
      detail: "来源正常，但页面没有收到能用的画面。停止后重新开始，仍不行时重启 PokoLoom。",
    };
  }
  return { title: "正在载入画面", detail: "" };
}

/** 横贯整幅画面的波浪线，和邮局注销邮票时盖的一样：这张已经作废，不是现在的样子。 */
function Void() {
  const id = useId();
  return (
    <svg className="pl-app-card-void" aria-hidden="true">
      <pattern id={id} width="32" height="22" patternUnits="userSpaceOnUse">
        <path d="M-32 11c5.6 -9 10.4 -9 16 0s10.4 9 16 0s10.4 -9 16 0s10.4 9 16 0s10.4 -9 16 0s10.4 9 16 0" />
      </pattern>
      <rect width="100%" height="100%" fill={`url(#${id})`} />
    </svg>
  );
}

/** 贴邮票处。小图的位置先印好，连上采集卡才贴上来。 */
function Blank({ onConnect }: { onConnect: () => void }) {
  const { lead, layout } = useStage();
  const small = lead !== "game";
  const { full, paper } = layout;
  // 铺满时四周留出一圈，虚线不贴着窗口边。
  const { x, y, width, height } = small
    ? paper
    : { x: full.game.x + 16, y: 16, width: full.game.width - 32, height: full.game.height - 32 };
  return (
    <button
      type="button"
      className="pl-app-slot pl-blank"
      data-lead={!small || undefined}
      style={{ left: x, top: y, width, height }}
      onClick={onConnect}
    >
      {!small && <Unmarked size={104}>选来源</Unmarked>}
      <strong>贴邮票处</strong>
      <span>连上采集卡，游戏画面就贴在这里</span>
      <Wordmark size={20} />
    </button>
  );
}
