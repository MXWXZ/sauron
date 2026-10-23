import { defineConfig } from "@lingui/cli"

export default defineConfig({
  locales: ["en-US", "zh-CN"],
  sourceLocale: "en-US",
  catalogs: [
    {
      path: "src/locales/{locale}/messages",
      include: ["src"],
    },
  ],
})
