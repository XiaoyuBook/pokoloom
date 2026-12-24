import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

export default defineConfig(({ mode }) => ({
  plugins: [react()],
  // 演示页直接读取仓库里的样本目录和示例蓝图。
  server: { fs: { allow: ["../.."] } },
  build:
    mode === "demo"
      ? { outDir: "dist-demo" }
      : {
          lib: {
            entry: { index: "src/index.ts", "core/index": "src/core/index.ts" },
            formats: ["es"],
            cssFileName: "style",
          },
          rollupOptions: { external: [/^react($|\/)/, /^react-dom($|\/)/, /^three($|\/)/] },
        },
  test: { include: ["test/**/*.test.{ts,tsx}"] },
}));
