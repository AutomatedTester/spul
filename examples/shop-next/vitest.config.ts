import { fileURLToPath } from "node:url";

import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

const at = (path: string) => fileURLToPath(new URL(path, import.meta.url));

export default defineConfig({
  plugins: [react()],
  resolve: {
    alias: {
      "@": at("./src"),
      // Outside Next.js's own build this package only throws.
      "server-only": at("./node_modules/server-only/empty.js"),
    },
  },
  test: {
    projects: [
      {
        extends: true,
        test: {
          name: "server",
          include: ["src/**/*.test.ts", "src/app/**/page.test.tsx"],
          environment: "node",
          setupFiles: ["./src/test/server.ts"],
        },
      },
      {
        extends: true,
        test: {
          name: "browser",
          include: ["src/**/*.test.tsx"],
          exclude: ["src/app/**/page.test.tsx"],
          environment: "jsdom",
          setupFiles: ["./src/test/browser.ts"],
        },
      },
    ],
  },
});
