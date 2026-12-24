import { spawnSync } from "node:child_process";
import { readFile, stat } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const packageJson = JSON.parse(await readFile(join(root, "package.json"), "utf8"));
const core = packageJson.exports["./core"];
if (core?.import !== "./dist/core/index.js" || core?.types !== "./dist/core/index.d.ts") {
  throw new Error("./core exports 未指向同一目录下的 JS 与声明文件");
}
await stat(join(root, "dist/core/index.js"));
await stat(join(root, "dist/core/index.d.ts"));
try {
  await stat(join(root, "dist/core.js"));
  throw new Error("dist/core.js 不应存在");
} catch (error) {
  if (error?.code !== "ENOENT") throw error;
}
const tsc = join(root, "node_modules/typescript/bin/tsc");
const result = spawnSync(process.execPath, [tsc, "--noEmit", "--ignoreConfig", "--module", "ESNext", "--moduleResolution", "bundler", "--target", "ES2022", "--skipLibCheck", "test/exports-consumer.ts"], {
  cwd: root,
  encoding: "utf8",
});
if (result.status !== 0) throw new Error(result.stdout + result.stderr);
console.log("package exports and declaration resolution: ok");
