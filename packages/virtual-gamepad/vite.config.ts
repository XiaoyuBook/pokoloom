import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

export default defineConfig(({ mode }) => ({
  plugins: [react()],
  build:
    mode === "demo"
      ? { outDir: "../demo-dist", emptyOutDir: true }
      : {
          lib: {
            entry: { index: "src/index.ts", "mock-client": "src/mock-client.ts" },
            formats: ["es" as const],
          },
          rollupOptions: { external: [/^react($|\/)/, /^react-dom($|\/)/] },
        },
  test: { include: ["test/**/*.test.{ts,tsx}"] },
}));
