import { Numeral } from "@pokoloom/island-editor/paper";
import type { EditorSession } from "@pokoloom/island-editor/core";
import { Suspense, lazy, useEffect, useRef, useSyncExternalStore } from "react";
import type { ReactNode } from "react";
import type { Theme } from "../theme";
import type { WorkspaceState } from "../useWorkspace";
import { Card, useStage } from "./Stage";

const Editor = lazy(() => import("./Editor"));

interface Props {
  files: WorkspaceState;
  /** 还在读取上次的内容时为 null。 */
  session: EditorSession | null;
  title: string;
  theme: Theme;
  /** 键盘现在归不归电脑。归主机时漏过来的键不是按给岛的。 */
  shortcuts: boolean;
  /** 没有物件可摆时，物件列表的位置写什么。 */
  emptyItems: ReactNode;
}

/** 岛。缩成小图时只剩画面，规划、镜头和撤销记录都不变。 */
export function Island({ files, session, title, theme, shortcuts, emptyItems }: Props) {
  const { lead, layout, moving } = useStage();
  const small = lead !== "island";
  // 互换途中还占着大半个窗口，不能马上换成小图的清晰度。
  const scale = !small ? 1 : moving ? 0.6 : layout.scales.island;
  const waiting = files.busy !== null && files.busy !== "start";

  // 文件操作期间编辑器不可操作，结束后把焦点还回去，快捷键才能继续用。
  const focused = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (!waiting) return;
    return () => {
      const { activeElement } = document;
      if (activeElement === null || activeElement === document.body) focused.current?.focus({ preventScroll: true });
    };
  }, [waiting]);

  const opening = (
    <p className="pl-app-opening" role="status">
      {files.restoring ? "正在打开上次的岛…" : "正在铺开小岛…"}
    </p>
  );
  return (
    <Card id="island" name={title} value={session && <Pieces session={session} />}>
      <div
        className="pl-app-island"
        inert={waiting}
        onFocus={(event) => {
          focused.current = event.target;
        }}
        onBlur={() => {
          // 因为不可操作而失去焦点时，上面还要用它；用户自己移走的就不用了。
          if (!waiting) focused.current = null;
        }}
      >
        {session ? (
          <Suspense fallback={opening}>
            <Editor
              session={session}
              assetPack={files.assetPack}
              title={title}
              theme={theme}
              scale={scale}
              shortcuts={shortcuts}
              emptyItems={emptyItems}
            />
          </Suspense>
        ) : (
          opening
        )}
      </div>
    </Card>
  );
}

function Pieces({ session }: { session: EditorSession }) {
  const total = usePieces(session);
  return (
    <p>
      <Numeral size={Math.min(22, 60 / String(total).length)}>{total}</Numeral>
      <small>件</small>
    </p>
  );
}

const never = () => () => {};
/** 规划里有多少件，改动时随之更新。 */
export const usePieces = (session: EditorSession | null): number =>
  useSyncExternalStore(session?.subscribe ?? never, () => session?.state.plan.pieces.size ?? 0);
