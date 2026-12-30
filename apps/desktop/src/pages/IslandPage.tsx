import { Suspense, lazy, useEffect, useRef } from "react";
import { FileOpener } from "../components/FileOpener";
import { IslandBar } from "../components/IslandBar";
import { href } from "../routes";
import type { WorkspaceState } from "../useWorkspace";

const IslandEditorPane = lazy(() => import("./IslandEditorPane"));

export function IslandPage({ files }: { files: WorkspaceState }) {
  const { session, blocked, workspace, busy, unsaved } = files;
  const { catalog, blueprint } = workspace;
  const waiting = busy !== null;

  // 文件操作期间编辑器不可操作，结束后把焦点还回去，快捷键才能继续用。
  const focused = useRef<Element | null>(null);
  useEffect(() => {
    if (!waiting) return;
    return () => {
      if (focused.current instanceof HTMLElement) focused.current.focus();
      focused.current = null;
    };
  }, [waiting]);

  if (session) {
    return (
      <>
        <p className="pl-app-doc">
          <span className="pl-app-file">{blueprint?.fileName ?? "新规划"}</span>
          <span className="pl-app-hint" role="status">
            {busy === "save"
              ? "正在保存…"
              : unsaved
                ? "有未保存的改动"
                : blueprint
                  ? "已保存"
                  : "还没有保存成文件"}
          </span>
        </p>
        <IslandBar files={files} />
        <div
          className="pl-app-editor"
          inert={waiting}
          onFocus={(event) => {
            focused.current = event.target;
          }}
        >
          <Suspense fallback={<p className="pl-app-empty">正在载入编辑器…</p>}>
            <IslandEditorPane files={files} session={session} />
          </Suspense>
        </div>
      </>
    );
  }
  if (blueprint && catalog) {
    return (
      <section>
        <h2>这份蓝图不能在沙盘里编辑</h2>
        <p>
          <span className="pl-app-file">{blueprint.fileName}</span>：{blocked}
        </p>
        <p>
          仍可在<a href={href("blueprints")}>蓝图仓库</a>查看内容和校验结果。要继续编辑，请换用匹配的素材目录、换一份蓝图，或新建规划。
        </p>
        <FileOpener kind="catalog" files={files} />
        <FileOpener kind="blueprint" files={files} />
        <button
          type="button"
          className="pl-app-button pl-app-secondary"
          disabled={waiting}
          onClick={() => void files.newPlan()}
        >
          新建规划
        </button>
      </section>
    );
  }
  return (
    <>
      <FileOpener kind="catalog" files={files} />
      <p className="pl-app-empty">
        {blocked ?? "先打开素材目录，沙盘才知道有哪些物件、各占几格。打开后可以新建规划，或编辑已有的蓝图。"}
      </p>
    </>
  );
}
