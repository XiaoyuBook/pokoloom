import { describe, expect, it } from "vitest";
import { readFileSync, readdirSync } from "node:fs";
import type { OpenOutcome, Workspace } from "./api";
import broken from "./api/fixtures/broken-blueprint.json";
import furniture from "./api/fixtures/furniture.json";
import ground from "./api/fixtures/ground.json";
import mismatched from "./api/fixtures/mismatched-blueprint.json";
import unchecked from "./api/fixtures/unchecked.json";
import errorCodes from "./api/fixtures/error-codes.json";
import openOutcomes from "./api/fixtures/open-outcomes.json";
import { issueMessage, limitMessage, pathLabel } from "./messages";

// Keep this list explicit: source scanning silently misses match-only codes.
const ISSUE_CODES = [
  "file_not_found", "file_permission_denied", "file_read_failed", "file_too_large",
  "invalid_json", "invalid_unicode", "json_depth", "duplicate_json_key",
  "schema_key_mismatch", "redline_url_media", "coordinate_system_mismatch",
  "source_identity_mismatch", "license_mismatch", "unknown_field_forbidden",
  "asset_key_invalid", "footprint_mismatch", "rotation_mode_mismatch",
  "rotation_bounds_mismatch", "permission_matrix", "cross_table_duplicate_id",
  "recipe_index_mismatch", "acquisition_recipe_mismatch", "invalid_header",
  "bounds_invalid", "bounds_overflow", "anchor_out_of_bounds", "out_of_bounds",
  "geometry_conflict", "placeable_missing", "fill_requires_unit_placeable",
  "rotation_not_allowed", "invalid_uid", "support_reference_invalid",
  "paint_part_invalid", "paint_empty", "paint_color_invalid", "paint_pattern_invalid",
  "paint_slot_invalid", "zone_conflict", "keep_overlap", "must_be_empty_overlap",
] as const;

const LIMIT_CODES = [
  "empty_blueprint", "catalog_ref_mismatch", "invalid_blueprint",
  "unverified_extension", "rotation_unverified", "auto_build_disabled",
  "multi_part_set", "install_type_unsupported", "verification_insufficient",
] as const;

// Runtime drift guard for every workspace fixture consumed by the UI. JSON
// imports intentionally widen tuples to number[], so the assertions below
// complement (rather than bypass) the API types used by the app tests.
const IPC_FIXTURES = { furniture, ground, unchecked };
const BLUEPRINT_FIXTURES = { broken, mismatched };
function typedOpenOutcomes(value: unknown): OpenOutcome[] {
  if (!Array.isArray(value) || value.length !== 3) throw new Error("open-outcomes fixture must have three variants");
  const statuses = value.map((entry) => (typeof entry === "object" && entry !== null ? (entry as { status?: unknown }).status : undefined));
  if (statuses.join(",") !== "opened,cancelled,failed") throw new Error("open-outcomes fixture status drift");
  for (const outcome of value) {
    if (typeof outcome !== "object" || outcome === null) throw new Error("invalid open outcome");
    const keys = Object.keys(outcome).sort();
    const status = (outcome as { status: string }).status;
    if (status === "cancelled" && keys.join(",") !== "status") throw new Error("cancelled shape drift");
    if (status === "opened" && keys.join(",") !== "snapshot,status") throw new Error("opened shape drift");
    if (status === "failed") {
      if (keys.join(",") !== "failure,status") throw new Error("failed shape drift");
      const failure = (outcome as { failure?: unknown }).failure;
      if (typeof failure !== "object" || failure === null || Object.keys(failure).sort().join(",") !== "code,detail,fileName") throw new Error("failure shape drift");
      const code = (failure as { code?: unknown }).code;
      if (typeof code !== "string" || !ISSUE_CODES.includes(code as (typeof ISSUE_CODES)[number])) throw new Error("failure code drift");
    }
  }
  return value as OpenOutcome[];
}
const IPC_OUTCOMES = typedOpenOutcomes(openOutcomes);

const workspaceFixture = (value: unknown): Workspace => value as Workspace;
const blueprintFixture = (value: unknown): NonNullable<Workspace["blueprint"]> =>
  value as NonNullable<Workspace["blueprint"]>;

function assertBlueprintShape(blueprint: NonNullable<Workspace["blueprint"]>) {
  expect(Object.keys(blueprint).sort()).toEqual([
    "bounds", "catalogId", "catalogVersion", "check", "entityCount", "fileName", "fillCount", "materialCount", "materials", "parts", "zoneCount",
  ]);
  expect(blueprint.bounds.min).toHaveLength(3);
  expect(blueprint.bounds.size).toHaveLength(3);
  if (blueprint.check.state === "checked") {
    expect(Number.isSafeInteger(blueprint.check.errorCount)).toBe(true);
    expect(blueprint.check.errorCount).toBeGreaterThanOrEqual(0);
    for (const issue of blueprint.check.errors) {
      expect(ISSUE_CODES).toContain(issue.code);
      expect(issueMessage(issue.code).fix).not.toBe("");
    }
    for (const reason of blueprint.check.reasons) expect(LIMIT_CODES).toContain(reason);
  }
}

describe("错误说明", () => {
  it("导出的 Rust 错误码清单与前端翻译严格相等", () => {
    const exported = errorCodes as { issues: string[]; limits: string[] };
    const translated = new Set(Object.keys({
      ...Object.fromEntries(ISSUE_CODES.map((code) => [code, true])),
      file_not_found: true, file_permission_denied: true, file_read_failed: true, file_too_large: true,
      pack_path_forbidden: true, pack_not_readable: true, pack_too_large: true, pack_too_many_files: true,
      blueprint_too_large: true, catalog_not_open: true, catalog_ref_mismatch: true, file_write_denied: true,
      disk_full: true, file_write_failed: true,
    }));
    expect(new Set(exported.issues)).toEqual(translated);
    expect(new Set(exported.limits)).toEqual(new Set(LIMIT_CODES));
  });
  it("覆盖 loom_core 和桌面后端的全部错误码与限制", () => {
    for (const code of ISSUE_CODES) {
      expect(issueMessage(code).title).not.toContain("未收录");
      expect(issueMessage(code).fix).not.toBe("");
    }
    for (const code of LIMIT_CODES) expect(limitMessage(code)).not.toContain("未收录");
  });

  it("Rust 错误码和限制码漂移会触发前端门禁", () => {
    const root = "../../crates/loom_core/src";
    const source = readdirSync(root)
      .filter((name) => name.endsWith(".rs"))
      .map((name) => readFileSync(root + "/" + name, "utf8"))
      .concat(readFileSync("src-tauri/src/workspace.rs", "utf8"))
      .join("\\n");
    const errors = [
      ...source.matchAll(/BlueprintError::new\(\s*"([a-z][a-z0-9_]+)"/g),
      ...source.matchAll(/io_error_code\([\s\S]*?=> "([a-z][a-z0-9_]+)"/g),
    ].map((match) => match[1]!);
    const limits = [...source.matchAll(/reasons\.push\(\s*"([a-z][a-z0-9_]+)"/g)].map((match) => match[1]!);
    const known = new Set<string>([...ISSUE_CODES, ...LIMIT_CODES]);
    const excluded = new Set(["serialization_failed", "errors_truncated"]);
    expect([...new Set(errors)].filter((code) => !known.has(code) && !excluded.has(code))).toEqual([]);
    expect([...new Set(limits)].filter((code) => !known.has(code))).toEqual([]);
  });

  it("IPC 夹具覆盖 Workspace 和 OpenOutcome 的结构变体", () => {
    expect(Object.keys(IPC_FIXTURES)).toHaveLength(3);
    for (const fixture of Object.values(IPC_FIXTURES)) {
      expect(Object.hasOwn(fixture, "catalog")).toBe(true);
      expect(Object.hasOwn(fixture, "blueprint")).toBe(true);
      const workspace = workspaceFixture(fixture);
      expect(Object.keys(workspace).sort()).toEqual(["blueprint", "catalog"]);
      if (workspace.catalog) {
        expect(Object.keys(workspace.catalog).sort()).toEqual(["catalogId", "catalogVersion", "entries", "fileName", "recipeCount"]);
      }
      if (workspace.blueprint) assertBlueprintShape(workspace.blueprint);
      expect(workspace.blueprint).toEqual(
        expect.objectContaining({ bounds: expect.anything(), materials: expect.any(Array), parts: expect.any(Array), check: expect.anything() }),
      );
    }
    for (const fixture of Object.values(BLUEPRINT_FIXTURES)) {
      const blueprint = blueprintFixture(fixture);
      assertBlueprintShape(blueprint);
      expect(blueprint).toEqual(
        expect.objectContaining({ bounds: expect.anything(), materials: expect.any(Array), parts: expect.any(Array), check: expect.anything() }),
      );
    }
    expect(IPC_OUTCOMES.map((outcome) => outcome.status)).toEqual(["opened", "cancelled", "failed"]);
    expect(IPC_OUTCOMES).toStrictEqual(openOutcomes);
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
