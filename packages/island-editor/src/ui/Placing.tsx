import { useEffect, useState } from "react";
import { type EditorSession, type PhaseFigures, type PlanAnswer, messageOf } from "../core";
import type { PlacingHost } from "./host";
import { useSession } from "./useSession";

/** 建筑停下多久以后去问施工规划。拖动途中一格一格经过的位置不问。 */
const ASK_AFTER_MS = 200;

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

/** 施工规划的答复读成会话认的样子。 */
function understood(answer: unknown): PlanAnswer {
  const fields = (answer ?? {}) as Record<string, unknown>;
  if (typeof fields.refused === "string") return { state: "refused", reason: fields.refused };
  const phase = (value: unknown): value is PhaseFigures =>
    typeof value === "object" &&
    value !== null &&
    (["steps", "blocks", "seconds", "energy"] as const).every((key) => {
      const n = (value as Record<string, unknown>)[key];
      return typeof n === "number" && Number.isFinite(n) && n >= 0;
    });
  if (phase(fields.build) && phase(fields.demolish)) {
    return { state: "ok", quote: { build: fields.build, demolish: fields.demolish } };
  }
  return { state: "failed", reason: "施工规划的答复看不懂" };
}

/**
 * 整栋落位：选一张蓝图，整栋拖到岛上。占地检查立刻标出问题；占地没问题的地方再问施工规划，
 * 它算得出计划才算“可以放”，这时才能确认和导出。只算不做：不发送任何设备输入。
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

  /** 选文件的框还开着。 */
  const [opening, setOpening] = useState(false);

  // 每停到一处占地没问题的地方，问一次施工规划。每一次请求有自己的编号，会话只认当前这一次的
  // 答复：挪走、挪走又挪回、换了岛数据以后，之前的答复都不作数。
  useEffect(() => {
    if (!placing || placing.verdict.state !== "unasked" || placing.check.issues.length > 0) return;
    const { quote } = host;
    if (!quote) return session.withoutPlanner();
    const timer = setTimeout(() => {
      const asked = session.askBuilding();
      if (!asked) return;
      quote(asked.placement).then(
        // 答复要么是原因、要么是看得懂的计划；别的一律当作没问到，不当成能搭。
        (answer: unknown) => session.answerBuilding(asked.ask, understood(answer)),
        (cause: unknown) => session.answerBuilding(asked.ask, { state: "failed", reason: messageOf(cause) }),
      );
    }, ASK_AFTER_MS);
    return () => clearTimeout(timer);
  }, [placing, host, session]);

  const run = async (label: string, action: () => Promise<unknown>) => {
    try {
      await action();
    } catch (cause) {
      session.notify("error", `${label}失败：${messageOf(cause)}`);
    }
  };
  const open = async () => {
    if (opening) return;
    setOpening(true);
    try {
      await run("整栋落位", async () => {
        // 选文件和代选位置要等一会儿，期间岛数据换了的话，照旧数据选的位置和说明都不再用。
        const land = session.land;
        const found = await host.openBuilding();
        if (found === null) return;
        const picked = session.land === land ? found : { source: found.source };
        // 先让施工规划看一眼：它搭不了的蓝图不必拖。
        const refused = await host.check?.(picked.source);
        if (refused) throw new Error(refused);
        // `at` 是 null 说明宿主找过了、没有合适的位置：照原样交给会话，它不会再自己满场地找。
        session.startBuilding(picked.source, picked.at);
        if (picked.hint) session.notify("info", picked.hint);
        onFocusView();
      });
    } finally {
      setOpening(false);
    }
  };
  const save = () => run("导出落位", () => host.savePlacement(session.exportPlacement()));

  if (!session.land) return null;
  if (!placing) {
    return (
      <div className="pl-placing">
        <button
          type="button"
          className="pl-stamp pl-flat"
          title="选一张蓝图，整栋拖到岛上量过的地方。只出施工计划，不操作游戏"
          disabled={opening}
          onClick={() => void open()}
        >
          <span className="pl-face">整栋落位</span>
        </button>
      </div>
    );
  }

  const { building, east, south, check, verdict, confirmed } = placing;
  const clear = check.issues.length === 0;
  return (
    <section className="pl-placing pl-letter" aria-label="整栋落位" data-edge="right" data-verdict={verdict.state}>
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
        {!clear && (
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
        )}
        {clear && (verdict.state === "unasked" || verdict.state === "asking") && (
          <p role="status">占地都量过、空着、一样高。正在问施工规划这里能不能搭……</p>
        )}
        {clear && verdict.state === "none" && (
          <p role="status">
            占地都量过、空着、一样高。能不能搭还要施工规划核对，这里没有施工规划可问，所以确认不了；请在桌面软件里落位。
          </p>
        )}
        {clear && verdict.state === "refused" && (
          <div role="alert">
            <strong>这里不能落位，施工规划搭不了：</strong>
            {verdict.reason}
            <p className="pl-muted">占地本身没有问题时，多半是施工要悬停的旁边一格被挡住了，换个位置试试。</p>
          </div>
        )}
        {clear && verdict.state === "failed" && (
          <div role="alert">
            <strong>没能问到施工规划，所以不能确认：</strong>
            {verdict.reason}
          </div>
        )}
        {clear && verdict.state === "ok" && (
          <>
            <p role="status">{confirmed ? "已确认落位。" : "这里可以放：施工规划核对过，算得出计划。"}</p>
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
                <Figures name="搭建" {...verdict.quote.build} />
                <Figures name="拆除" {...verdict.quote.demolish} />
              </tbody>
            </table>
          </>
        )}
        <div className="pl-new-actions">
          <button
            type="button"
            className="pl-stamp pl-flat"
            disabled={!clear || verdict.state !== "ok" || confirmed}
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
            disabled={!confirmed}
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
