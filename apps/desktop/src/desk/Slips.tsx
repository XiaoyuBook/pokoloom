import { Icon } from "@pokoloom/island-editor/paper";
import { describeRelease, describeStop } from "@pokoloom/virtual-gamepad";
import type { GamepadSession, SessionView } from "@pokoloom/virtual-gamepad";
import { useState, useSyncExternalStore } from "react";
import type { ReactNode } from "react";
import { DEVICES } from "../api";
import type { DeviceController, DeviceState, DeviceView, GamepadView } from "../api";

interface Props {
  gamepad: GamepadSession;
  devices?: DeviceController | undefined;
  syncUncertain: boolean;
}

const never = () => () => {};
const NO_DEVICES: DeviceState = { available: false, choice: null, chosen: false, view: null };
const noDevices = () => NO_DEVICES;
type UnreleasedBoard = GamepadView["unreleased"][number];

/** 顶上的字条：急停和断线之后的结果，以及不能不知道的提醒。看过可以收成一行，不会自己消失。 */
export function Slips({ gamepad, devices, syncUncertain }: Props) {
  const view = useSyncExternalStore(gamepad.subscribe, gamepad.getView);
  const deviceState = useSyncExternalStore(devices?.subscribe ?? never, devices?.getDevices ?? noDevices);
  const report = describeStop(view);
  const primary = matchPrimaryUnreleased(view, report, deviceState.view);
  const others = deviceState.view?.unreleased.filter((one) => one !== primary) ?? [];
  const about = primary && `${primary.device}:${primary.port}:${view.controller.generation}`;
  return (
    <div className="pl-app-slips">
      <div className="pl-app-stop-result" role="alert">
        {report && (
          <Slip
            about={about}
            result={report.result}
            title={
              <>
                {primary && `「${DEVICES[primary.device].name}」（${primary.port}）`}
                {report.title}
              </>
            }
          >
            {report.next}
          </Slip>
        )}
        {/* 之前用过、没有回报过松键的开发板。换了设备也留着。 */}
        {others.map((release) => {
          const { title, next } = describeRelease(release);
          return (
            <Slip
              key={`${release.device}:${release.port}`}
              result={release.result}
              title={`之前用的「${DEVICES[release.device].name}」（${release.port}），${title}`}
            >
              {`${next}这块开发板重新连上后不再提醒。`}
            </Slip>
          );
        })}
      </div>
      {syncUncertain && (
        <p className="pl-app-slip" role="status">
          暂时不能确认改动有没有保存，关闭窗口时会先问你。
        </p>
      )}
    </div>
  );
}

interface SlipProps {
  result: string;
  title: ReactNode;
  /** 说的是哪块板的哪一次。正在连接时说不清，为 null，算没有变。 */
  about?: string | null;
  children: string;
}

/** 又有了新的结果就重新展开，哪怕和收起的那次一字不差。 */
function Slip({ result, title, about = null, children }: SlipProps) {
  const [folded, setFolded] = useState<{ text: string; about: string | null } | null>(null);
  if (folded && (folded.text !== children || (about !== null && folded.about !== about))) setFolded(null);
  const open = folded === null;
  return (
    <div className="pl-app-slip" data-result={result} data-folded={!open || undefined}>
      <p>
        <strong>{title}</strong>
        {open && children}
      </p>
      <button
        type="button"
        aria-expanded={open}
        title={open ? "收成一行" : "展开"}
        onClick={() => setFolded(open ? { text: children, about } : null)}
      >
        <Icon name={open ? "fold" : "unfold"} size={16} />
        <span className="pl-unseen">{open ? "收起说明" : "展开说明"}</span>
      </button>
    </div>
  );
}

/** 主字条已经明确涵盖同一块真板（且附带其端口名）时返回该条，避免下方重复显示。 */
function matchPrimaryUnreleased(
  view: SessionView,
  report: ReturnType<typeof describeStop>,
  raw: DeviceView | null,
): UnreleasedBoard | null {
  if (report === null || report.result === "pending") return null;
  if (view.stop?.phase !== "done" || !view.stop.reported || view.controller.connection === "connecting") return null;
  const release = raw?.release ?? null;
  if (release === null || view.controller.release !== release) return null;
  if (release.generation !== view.controller.generation) return null;
  return (
    raw?.unreleased.find(
      (one) =>
        one.latest &&
        one.device === release.device &&
        one.cause === release.cause &&
        one.result === release.result &&
        one.holdsOnLinkLoss === release.holdsOnLinkLoss,
    ) ?? null
  );
}
