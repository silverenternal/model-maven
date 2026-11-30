import { defineConfig } from "vite";

export default defineConfig({
  build: {
    outDir: "embedded",
    cssCodeSplit: false,
    rolldownOptions: {
      output: {
        entryFileNames: "workbench.js",
        assetFileNames: "workbench[extname]",
      },
    },
  },
});
