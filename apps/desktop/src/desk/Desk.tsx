import { Icon, Numeral, Postmark, Unmarked } from "@pokoloom/island-editor/paper";
import type { IconName } from "@pokoloom/island-editor/paper";
import type { EditorSession } from "@pokoloom/island-editor/core";
import { describeConnection } from "@pokoloom/virtual-gamepad";
import type { GamepadSession } from "@pokoloom/virtual-gamepad";
import { useState, useSyncExternalStore } from "react";
import type { ReactNode } from "react";
import { isCapturing } from "../api";
import type { BlueprintView, CaptureController, Check, DeviceController, DeviceState } from "../api";
import { SOURCES, describeCapture } from "../components/capture";
import { count } from "../format";
import { usePieces } from "../stage/Island";
import type { WorkspaceState } from "../useWorkspace";
import { TICKET_OF, TONES } from "./papers";
import type { PaperId, TicketId } from "./papers";

interface Props {
  files: WorkspaceState;
  session: EditorSession | null;
  title: string;
  gamepad: GamepadSession;
  devices: DeviceController | undefined;
  capture: CaptureController;
  /** 从哪一枚票签后面抽出了信纸。 */
  open: PaperId | null;
  onOpen: (paper: PaperId) => void;
  /** 建造或看游戏时缩成一小排，把地方让给画面。 */
  small: boolean;
}

/** 左下角的三枚票签：蓝图、画面、设备。还没办的是虚线圈，办成了就盖上邮戳。 */
export function Desk({ files, session, title, gamepad, devices, capture, open, onOpen, small }: Props) {
  const shared = { small, open, onOpen };
  return (
    <div className="pl-app-desk" data-small={small || undefined}>
      {files.workspace.catalog || files.workspace.blueprint ? (
        <PlanTicket {...shared} files={files} session={session} title={title} />
      ) : (
        <CatalogTicket {...shared} files={files} />
      )}
      <div className="pl-app-desk-links" role="group" aria-label="设备状态">
        <PictureTicket {...shared} capture={capture} />
        <DeviceTicket {...shared} gamepad={gamepad} devices={devices} />
      </div>
    </div>
  );
}

interface Shared {
  small: boolean;
  open: PaperId | null;
  onOpen: (paper: PaperId) => void;
}

interface TicketProps extends Shared {
  id: TicketId;
  /** 还没办的：只有虚线，没有纸。 */
  blank?: boolean | undefined;
  icon?: IconName | undefined;
  /** 大字的面值，代替图标。 */
  value?: ReactNode;
  name: ReactNode;
  state: ReactNode;
  /** 右上角：邮戳，或写着下一步的虚线圈。 */
  mark: ReactNode;
  /** 窗口窄得放不下邮戳时，写在图标旁边的两个字。 */
  word?: string;
  /** 盖了邮戳，情况已经写在上面，不必再写一行。读屏软件仍会念。 */
  stamped?: boolean;
  /** 贴在票签上沿的提醒，大小票签上都看得到。读屏软件念 `state` 里的。 */
  note?: string | false;
  title: string;
}

function Ticket(props: TicketProps) {
  const { id, blank = false, icon, value, name, state, mark, word, small, stamped = false, note, open, title, onOpen } = props;
  const tone = TONES[id];
  const raised = open !== null && TICKET_OF[open] === id;
  return (
    <div className={blank ? "pl-app-ticket pl-blank" : "pl-app-ticket pl-stamp"} data-tone={tone} data-open={raised || undefined}>
      <button
        type="button"
        className={blank ? "pl-app-ticket-face" : "pl-app-ticket-face pl-face"}
        data-tone={blank ? undefined : tone}
        data-ticket={id}
        aria-expanded={open === id}
        title={title}
        onClick={() => onOpen(id)}
      >
        {value || (icon && <Icon name={icon} size={small ? 22 : 28} />)}
        {small && word && (
          <i className="pl-app-ticket-word" aria-hidden="true">
            {word}
          </i>
        )}
        <b>{name}</b>
        <small className={stamped ? "pl-unseen" : undefined}>{state}</small>
      </button>
      <div className="pl-app-ticket-mark" data-tone={blank ? undefined : tone}>
        {mark}
      </div>
      {note && (
        <span className="pl-app-ticket-note" aria-hidden="true">
          {note}
        </span>
      )}
    </div>
  );
}

const ring = (small: boolean) => (small ? 42 : 50);
const stamp = (small: boolean) => (small ? 42 : 60);

/** 没有素材目录时，先要有它，才知道能摆什么。 */
function CatalogTicket({ files, ...shared }: Shared & { files: WorkspaceState }) {
  const { small } = shared;
  const { available, busy, restoring } = files;
  return (
    <Ticket
      {...shared}
      id="plan"
      blank
      icon="blocks"
      name={small ? "目录" : "素材目录"}
      state={restoring ? "正在打开上次的" : "打开后能摆东西"}
      title="蓝图和素材目录"
      mark={
        <button
          type="button"
          disabled={!available || busy !== null}
          title={available ? "打开素材目录" : "浏览器里打不开文件，需要桌面软件"}
          onClick={() => void files.open("catalog")}
        >
          <Unmarked size={ring(small)}>打开</Unmarked>
          <span className="pl-unseen">素材目录</span>
        </button>
      }
    />
  );
}

interface PlanTicketProps extends Shared {
  files: WorkspaceState;
  session: EditorSession | null;
  title: string;
}
function PlanTicket({ files, session, title, ...shared }: PlanTicketProps) {
  const { small } = shared;
  const { available, busy, blocked, unsaved } = files;
  const { catalog, blueprint } = files.workspace;
  const editing = files.session;
  const pieces = usePieces(session);
  const total = editing ? pieces : blueprint ? piecesIn(blueprint) : 0;
  const saved = blueprint !== null && !unsaved;
  const savedAt = useSince(saved ? blueprint : null);
  const idle = !available || busy !== null;

  let mark: ReactNode;
  if (!catalog) {
    mark = <Action small={small} word="打开" what="素材目录" disabled={idle} onClick={() => void files.open("catalog")} />;
  } else if (busy === "save") {
    mark = <Unmarked size={ring(small)}>正在保存</Unmarked>;
  } else if (editing && (unsaved || (!blueprint && pieces > 0))) {
    mark = <Action small={small} word="保存" what="蓝图" disabled={idle} onClick={() => void files.save()} />;
  } else if (blueprint) {
    mark = <Postmark size={stamp(small)} top="蓝图" middle={savedAt} bottom="已保存" brief="已存" />;
  } else {
    mark = <Action small={small} word="打开" what="蓝图" disabled={idle} onClick={() => void files.open("blueprint")} />;
  }
  return (
    <Ticket
      {...shared}
      id="plan"
      icon="file"
      value={
        total !== null && (
          <span className="pl-app-ticket-value">
            <Numeral size={small || total > 9999 ? 18 : 28}>{total}</Numeral>
            <i>件</i>
          </span>
        )
      }
      name={small ? "蓝图" : title}
      state={
        !catalog
          ? "还缺素材目录"
          : blocked
            ? "不能在岛上编辑"
            : unsaved
              ? "改动没保存"
              : blueprint
                ? checkSummary(blueprint.check)
                : "还没有保存成文件"
      }
      mark={mark}
      title="蓝图：保存、打开、新建，材料和校验"
    />
  );
}

/** 文件里要摆多少件，一整片填充按格数算。种类太多没有列全，或者多得离谱时，不写数字。 */
function piecesIn({ materials, materialCount }: BlueprintView): number | null {
  const total = materials.reduce((sum, { quantity }) => sum + Number(quantity), 0);
  return materialCount > materials.length || total > 99_999 ? null : total;
}

function Action({ small, word, what, disabled, onClick }: {
  small: boolean;
  word: string;
  what: string;
  disabled: boolean;
  onClick: () => void;
}) {
  return (
    <button type="button" disabled={disabled} title={`${word}${what}`} onClick={onClick}>
      <Unmarked size={ring(small)}>{word}</Unmarked>
      <span className="pl-unseen">{what}</span>
    </button>
  );
}

export function checkSummary(check: Check): string {
  if (check.state === "not_checked") return "尚未校验";
  if (check.errorCount > 0) return `有 ${count(check.errorCount)} 处错误`;
  return check.catalogMatches ? "没有发现错误" : "未完整校验";
}

function PictureTicket({ capture, ...shared }: Shared & { capture: CaptureController }) {
  const { small } = shared;
  const state = useSyncExternalStore(capture.subscribe, capture.getState);
  const { view } = state;
  const { state: phase, label } = describeCapture(state);
  const live = phase === "connected";
  const since = useSince(live ? view.generation : null);
  const running = isCapturing(view) || view.phase === "failed" || view.phase === "stopping";
  const word = running ? RINGS[phase] : "选来源";
  const kind = view.source === "testPattern" ? "测试" : "实时";
  return (
    <Ticket
      {...shared}
      id="picture"
      blank={!running}
      icon="screen"
      name={small ? "画面" : running && view.source ? SOURCES[view.source].split("（")[0] : "游戏画面"}
      stamped={live}
      state={
        <>
          {label}
          {view.unreleased && <span className="pl-unseen">（有设备未释放）</span>}
        </>
      }
      note={view.unreleased && (small ? "未释放" : "有设备未释放")}
      mark={
        live ? (
          <Postmark size={stamp(small)} top="采集" middle={since} bottom={kind} brief={kind} />
        ) : (
          <Unmarked size={ring(small)}>{word}</Unmarked>
        )
      }
      word={live ? kind : running ? word : "未连"}
      title="连接采集卡，看游戏画面"
    />
  );
}
/** 还没连好时，圈里写什么。 */
const RINGS: Record<string, string> = {
  connecting: "稍候",
  stalled: "已停",
  stopped: "重选",
};

function DeviceTicket({ gamepad, devices, ...shared }: Shared & {
  gamepad: GamepadSession;
  devices: DeviceController | undefined;
}) {
  const { small } = shared;
  const view = useSyncExternalStore(gamepad.subscribe, gamepad.getView);
  const { choice } = useSyncExternalStore(devices?.subscribe ?? never, devices?.getDevices ?? noDevices);
  const { state, label } = describeConnection(view);
  const { device, generation } = view.controller;
  const linked = state === "connected" || state === "occupied";
  const since = useSince(linked ? generation : null);
  const known = state !== "disconnected" && device !== null;
  const ringed = state === "connecting" ? "稍候" : state === "stopped" ? "重连" : "连接";
  // 小票上没有设备的名字。模拟的要写明，不能看着像真的。
  const brief = state === "occupied" ? "施工" : device?.simulated ? "模拟" : "已连";
  return (
    <Ticket
      {...shared}
      id="device"
      blank={state === "disconnected"}
      icon="chip"
      name={small ? "设备" : known ? device.name : "输入设备"}
      stamped={linked}
      state={
        <>
          {label}
          {small && device?.simulated && known && "（模拟设备）"}
        </>
      }
      mark={
        linked ? (
          <Postmark
            size={stamp(small)}
            top={device?.simulated ? "模拟" : (choice?.port ?? "串口")}
            middle={since}
            bottom={state === "occupied" ? "施工中" : "已连接"}
            brief={brief}
          />
        ) : (
          <Unmarked size={ring(small)}>{ringed}</Unmarked>
        )
      }
      word={linked ? brief : state === "disconnected" ? "未连" : state === "stopped" ? "已停" : ringed}
      title="连接开发板，操作主机"
    />
  );
}

const never = () => () => {};
const NO_DEVICES: DeviceState = { available: false, choice: null, chosen: false, view: null };
const noDevices = () => NO_DEVICES;

/** 从什么时刻开始，盖在邮戳上。`what` 换了就重新记，为 null 时表示还没有。 */
export function useSince(what: unknown): string {
  const [mark, setMark] = useState<{ what: unknown; at: string }>({ what: null, at: "" });
  if (mark.what === what) return mark.at;
  const next = { what, at: what === null ? "" : clock() };
  setMark(next);
  return next.at;
}
const clock = () => new Date().toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit", hour12: false });
