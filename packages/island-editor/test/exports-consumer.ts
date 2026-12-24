import { EditorSession, IslandEditor, vec } from "@pokoloom/island-editor";
import { Plan, vec as coreVec } from "@pokoloom/island-editor/core";

declare const catalog: Parameters<typeof EditorSession.empty>[0];
void new Plan(catalog, { min: coreVec(0, 0, 0), size: vec(1, 1, 1) });
void IslandEditor;
