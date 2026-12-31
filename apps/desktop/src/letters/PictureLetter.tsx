import { useEffect, useSyncExternalStore } from "react";
import { isCapturing } from "../api";
import type { CaptureController, SourceGroup } from "../api";
import { CaptureRate, CaptureUnreleasedNotice, SOURCES, describeCapture } from "../components/capture";
import { Fold, Letter } from "../desk/Letter";
import { issueMessage } from "../messages";

interface Props {
  capture: CaptureController;
  /** 此刻按 F 能不能互换。 */
  shortcut: boolean;
  onClose: () => void;
}

/** 选画面来源，看采集的情况，停止采集。点哪个来源就连哪个，从不自己连。 */
export function PictureLetter({ capture, shortcut, onClose }: Props) {
  const state = useSyncExternalStore(capture.subscribe, capture.getState);
  const { available, view, groups } = state;
  const running = isCapturing(view);
  const waitForList = available && !running && groups === null;
  useEffect(() => {
    if (waitForList) void capture.refresh();
  }, [waitForList, capture]);

  const busy = running || view.phase === "stopping";
  const { label } = describeCapture(state);
  const title = busy && view.source ? SOURCES[view.source] : "游戏画面";
  return (
    <Letter
      from="picture"
      title={title}
      onClose={onClose}
      cover={
        <div className="pl-app-letter-line">
          <p>
            {label === title
              ? "不是主机画面，用来检查显示"
              : busy || view.phase === "failed"
                ? label
                : "连上采集卡，就能看到主机画面。"}
          </p>
          {busy && (
            <button type="button" className="pl-button" disabled={!running} onClick={() => void capture.stop()}>
              停止采集
            </button>
          )}
        </div>
      }
    >
      {busy ? (
        <Fold>
          <CaptureRate capture={capture} />
          <p>{`点小图${shortcut ? "，或者按 F" : ""}，岛和游戏画面就互换。`}</p>
          <p className="pl-app-hint">只用来观看，不录制，也不识别内容。</p>
        </Fold>
      ) : available ? (
        <Sources capture={capture} />
      ) : (
        <Fold>
          <p>浏览器里不能采集画面，需要桌面软件。</p>
        </Fold>
      )}
      {view.unreleased && (
        <Fold>
          <CaptureUnreleasedNotice />
        </Fold>
      )}
    </Letter>
  );
}

function Sources({ capture }: { capture: CaptureController }) {
  const { view, groups, listing, problem } = useSyncExternalStore(capture.subscribe, capture.getState);
  const code = problem ?? view.error;
  const issue = code && issueMessage(code);
  const listed = groups?.filter((group) => group.items.length > 0) ?? [];
  return (
    <>
      {issue && (
        <Fold>
          <p role="alert">
            <strong>{issue.title}。</strong>
            {issue.fix}
          </p>
        </Fold>
      )}
      <Fold title="画面来源">
        {listed.map((group) => (
          <Group key={group.kind} group={group} disabled={listing} onPick={(id) => void capture.start(id)} />
        ))}
        <p className="pl-app-hint" role="status">
          {groups !== null ? adviceFor(groups) : problem === null ? "正在查找…" : "没有列出来源。点「刷新来源」再试一次。"}
        </p>
        <button type="button" className="pl-button" disabled={listing} onClick={() => void capture.refresh()}>
          {listing ? "正在查找…" : "刷新来源"}
        </button>
      </Fold>
    </>
  );
}

function Group({ group: { kind, items }, disabled, onPick }: {
  group: SourceGroup;
  disabled: boolean;
  onPick: (id: number) => void;
}) {
  return (
    <div className="pl-app-picks" role="group" aria-label={SOURCES[kind]}>
      {items.map(({ id, name }) => (
        <button
          key={id}
          type="button"
          className="pl-app-pick"
          title={name || undefined}
          disabled={disabled}
          onClick={() => onPick(id)}
        >
          <b>{name || "彩条测试画面"}</b>
          <small>{name ? SOURCES[kind] : "不是主机画面，用来检查显示"}</small>
        </button>
      ))}
    </div>
  );
}

function adviceFor(groups: readonly SourceGroup[]): string {
  const failed = groups.filter((group) => group.failed).map((group) => group.kind);
  const cards = failed.filter((kind) => kind !== "obsWindow");
  const missing = [
    failed.includes("obsWindow") &&
      "查不到投影窗口属于哪个程序。让 OBS 和 PokoLoom 以相同权限运行（都用管理员身份，或都不用），再刷新来源。",
    cards.length > 0 && `没能列出${cards.map((kind) => SOURCES[kind]).join("、")}，其他来源仍可使用。`,
  ].filter(Boolean);
  if (missing.length > 0) return missing.join("");
  return groups.some((group) => group.kind === "obsWindow" && group.items.length === 0)
    ? "没有找到 OBS 投影窗口。在 OBS 里右键预览画面，选「窗口投影」，再刷新来源。"
    : "OBS 正在使用采集卡时，请选 OBS 窗口。";
}
