import { spawnSync } from "node:child_process";
import { readFile, stat } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const packageJson = JSON.parse(await readFile(join(root, "package.json"), "utf8"));
const core = packageJson.exports["./core"];
const main = packageJson.exports["."];
const paper = packageJson.exports["./paper"];
const style = packageJson.exports["./style.css"];
if (main?.types !== "./dist/index.d.ts" || main?.import !== "./dist/index.js") {
  throw new Error("主入口 exports 未指向 dist/index.js 与 dist/index.d.ts");
}
if (core?.import !== "./dist/core/index.js" || core?.types !== "./dist/core/index.d.ts") {
  throw new Error("./core exports 未指向同一目录下的 JS 与声明文件");
}
if (paper?.import !== "./dist/paper/index.js" || paper?.types !== "./dist/paper/index.d.ts") {
  throw new Error("./paper exports 未指向同一目录下的 JS 与声明文件");
}
if (style !== "./dist/style.css") throw new Error("样式 exports 未指向 dist/style.css");
await stat(join(root, "dist/index.js"));
await stat(join(root, "dist/index.d.ts"));
await stat(join(root, "dist/core/index.js"));
await stat(join(root, "dist/core/index.d.ts"));
await stat(join(root, "dist/paper/index.js"));
await stat(join(root, "dist/paper/index.d.ts"));
await stat(join(root, "dist/style.css"));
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
const coreRuntime = await import(pathToFileURL(join(root, "dist/core/index.js")));
if (typeof coreRuntime.Plan !== "function" || typeof coreRuntime.vec !== "function") {
  throw new Error("./core ESM runtime export 缺失");
}
const { createServer } = await import("vite");
const vite = await createServer({ root, server: { middlewareMode: true }, appType: "custom" });
try {
  const mainRuntime = await vite.ssrLoadModule("/dist/index.js");
  if (typeof mainRuntime.IslandEditor !== "function" || typeof mainRuntime.EditorSession !== "function") {
    throw new Error("主入口 ESM runtime export 缺失");
  }
} finally {
  await vite.close();
}
console.log("package exports and declaration resolution: ok");
