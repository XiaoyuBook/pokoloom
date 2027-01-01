import { useEffect, useState } from "react";
import { type EditorSession, type PhaseFigures, type Placing as Placed, messageOf } from "../core";
import type { PlacementAnswer, PlacingHost } from "./host";
import { useSession } from "./useSession";

/** 施工规划的答复：还在算、算出来了、不肯算，或者这个宿主没有施工规划可问。 */
type Plan = "asking" | "none" | PlacementAnswer;

const minutes = (seconds: number) =>
  seconds < 60 ? `${seconds} 秒` : `${Math.floor(seconds / 60)} 分 ${seconds % 60} 秒`;

function Figures({ name, steps, blocks, seconds, energy }: PhaseFigures & { name: string }) {
  return (
    <tr>
      <th scope="row">{name}</th>
      <td>{steps} 步</td>
      <td>{blocks} 块</td>
      <td title={`${seconds} 秒`}>{minutes(seconds)}</td>
      <td>约 {energy}%</td>
    </tr>
  );
}

/**
 * 整栋落位：选一张蓝图，整栋拖到岛上，占地没有问题就确认，确认后给出施工计划并可以导出。
 * 只算不做：不发送任何设备输入。
 */
export function Placing({
  session,
  host,
  onFocusView,
}: {
  session: EditorSession;
  host: PlacingHost;
  /** 按钮用完以后把焦点交回画面，方向键接着能挪。 */
  onFocusView: () => void;
}) {
  const placing = useSession(session, (s) => s.building);
  // 换了地形以后，能不能落位要重新看。
  useSession(session, (s) => s.plan.terrain);
  const [plan, setPlan] = useState<{ readonly of: Placed; readonly answer: Plan } | null>(null);
  const confirmed = placing?.confirmed ? placing : null;

  // 确认以后问一次施工规划。挪动、取消以后，旧的答复作废。
  useEffect(() => {
    if (!confirmed) return setPlan(null);
    if (!host.quote) return setPlan({ of: confirmed, answer: "none" });
    let stale = false;
    setPlan({ of: confirmed, answer: "asking" });
    host.quote(session.exportPlacement()).then(
      (answer) => stale || setPlan({ of: confirmed, answer }),
      (cause: unknown) => stale || setPlan({ of: confirmed, answer: { refused: messageOf(cause) } }),
    );
    return () => {
      stale = true;
    };
  }, [confirmed, host, session]);

  const run = async (label: string, action: () => Promise<unknown>) => {
    try {
      await action();
    } catch (cause) {
      session.notify("error", `${label}失败：${messageOf(cause)}`);
    }
  };
  const open = () =>
    run("整栋落位", async () => {
      const source = await host.openBuilding();
      if (source === null) return;
      // 先让施工规划看一眼：它搭不了的蓝图不必拖。
      const refused = await host.check?.(source);
      if (refused) throw new Error(refused);
      session.startBuilding(source);
      onFocusView();
    });
  const save = () => run("导出落位", () => host.savePlacement(session.exportPlacement()));

  if (!session.land) return null;
  if (!placing) {
    return (
      <div className="pl-placing">
        <button
          type="button"
          className="pl-stamp pl-flat"
          title="选一张蓝图，整栋拖到岛上量过的地方。只出施工计划，不操作游戏"
          onClick={() => void open()}
        >
          <span className="pl-face">整栋落位</span>
        </button>
      </div>
    );
  }

  const { building, east, south, check } = placing;
  const answer = plan?.of === placing ? plan.answer : null;
  // 施工规划不肯算的，也算没有落成。
  const refused = typeof answer === "object" && answer !== null && "refused" in answer ? answer.refused : null;
  const quote = typeof answer === "object" && answer !== null && "build" in answer ? answer : null;
  return (
    <section className="pl-placing pl-letter" aria-label="整栋落位" data-edge="right">
      <div className="pl-fold">
        <h3>整栋落位</h3>
        <p>
          {building.width}×{building.height}×{building.depth}，{building.blocks} 块。镜头朝南。
        </p>
        <p data-part="at">
          最西最北一格：东 {east}，南 {south}
          {check.ground !== null && `，地面高 ${check.ground}`}
        </p>
        <p className="pl-muted">拖着建筑挪动，或用方向键一格一格挪；松手停在整格上。</p>
        {check.issues.length > 0 ? (
          <div role="alert">
            <strong>这里不能落位，标着红色斜线的是出问题的格：</strong>
            <ul>
              {check.issues.map((issue) => (
                <li key={issue.kind} data-issue={issue.kind}>
                  {issue.message}
                </li>
              ))}
            </ul>
          </div>
        ) : (
          <p role="status">{confirmed ? "已确认落位。" : "这里可以放：占地都量过、空着、一样高。"}</p>
        )}
        {answer === "asking" && <p role="status">正在算施工计划……</p>}
        {answer === "none" && <p className="pl-muted">施工计划要在桌面软件里算；这里可以先导出落位。</p>}
        {refused !== null && (
          <div role="alert">
            <strong>施工规划不接受这个落位：</strong>
            {refused}
          </div>
        )}
        {quote && (
          <table className="pl-quote">
            <caption>施工计划（只是估算，没有发送任何操作）</caption>
            <thead>
              <tr>
                <th scope="col" />
                <th scope="col">步骤</th>
                <th scope="col">方块</th>
                <th scope="col">预计用时</th>
                <th scope="col">预计能量</th>
              </tr>
            </thead>
            <tbody>
              <Figures name="搭建" {...quote.build} />
              <Figures name="拆除" {...quote.demolish} />
            </tbody>
          </table>
        )}
        <div className="pl-new-actions">
          <button
            type="button"
            className="pl-stamp pl-flat"
            disabled={check.issues.length > 0 || placing.confirmed}
            onClick={() => {
              session.confirmBuilding();
              onFocusView();
            }}
          >
            <span className="pl-face">确认落位</span>
          </button>
          <button
            type="button"
            className="pl-stamp pl-flat"
            disabled={!placing.confirmed || refused !== null || answer === "asking"}
            title="存成落位文件：蓝图、岛坐标和朝向"
            onClick={() => void save()}
          >
            <span className="pl-face">导出落位</span>
          </button>
          <button type="button" className="pl-stamp pl-flat" onClick={() => session.cancelBuilding()}>
            <span className="pl-face">取消</span>
          </button>
        </div>
      </div>
    </section>
  );
}
