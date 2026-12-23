import { readFileSync, readdirSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { issueMessage, limitMessage, pathLabel } from "./messages";

const read = (path: string) => readFileSync(path, "utf8");

describe("错误说明", () => {
  it("覆盖 loom_core 和桌面后端的全部错误码与限制", () => {
    const core = "../../crates/loom_core/src";
    const files = readdirSync(core).map((name) => read(`${core}/${name}`));
    const source = [...files, read("src-tauri/src/workspace.rs")].join("\n");
    // 错误码后面总跟着位置或说明，据此从源码里取出全部错误码。
    const errors = [...source.matchAll(/"([a-z]+(?:_[a-z0-9]+)+)",\s*(?:["&]|format!|id\b|e\.|path|name)/g)]
      .map((m) => m[1]!);
    expect(errors).toEqual(expect.arrayContaining(["geometry_conflict", "footprint_mismatch", "file_too_large"]));
    const known = (code: string) =>
      !issueMessage(code).title.includes("未收录") || !limitMessage(code).includes("未收录");
    // 同样写法的字段名和取值，以及只在导出时出现的 serialization_failed。
    const notCodes = new Set(
      "serialization_failed support_entity_uid original_sample upstream_pinned width_x height_y y_cw".split(" "),
    );
    expect([...new Set(errors)].filter((code) => !known(code) && !notCodes.has(code))).toEqual([]);
  });

  it("不认识的错误码也有说明", () => {
    expect(issueMessage("brand_new").title).toContain("brand_new");
    expect(issueMessage("constructor").title).toContain("未收录");
  });
});

it.each([
  ["$", "整个文件"],
  ["fills[0]", "填充 1"],
  ["fills[2].paint[1]", "填充 3，涂装 2"],
  ["entities[3](bench-3).attach.entity_uid", "物件 bench-3"],
  ["entities[3]()", "物件 4"],
  ["zones[1].bounds", "区域 2"],
  ["something.else", "something.else"],
])("位置 %s", (path, label) => expect(pathLabel(path)).toBe(label));
