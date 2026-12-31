import { unified } from "@astrojs/markdown-remark";
import starlight from "@astrojs/starlight";
import { defineConfig } from "astro/config";
import { ADDRESS as DEMO } from "./src/lib/demo.ts";
import { guides, menu } from "./src/lib/guides.ts";
import { SITE } from "./src/lib/markdown.ts";
import { ADDRESS, TITLE as NUMBERS } from "./src/numbers/numbers.ts";
import { BRANCH, REPOSITORY } from "./src/lib/repository.ts";

export default defineConfig({
  site: SITE,
  trailingSlash: "always",
  // Straight quotes and "--" stay as they are typed: they are in commands.
  markdown: { processor: unified({ remarkPlugins: [guides], smartypants: false }) },
  integrations: [
    starlight({
      title: "spul",
      description: "One tool for building and testing web apps, including the services behind them.",
      logo: { src: "./src/assets/mark.svg", alt: "" },
      favicon: "/favicon.svg",
      social: [{ icon: "github", label: "GitHub", href: REPOSITORY }],
      editLink: { baseUrl: `${REPOSITORY}/edit/${BRANCH}/site/` },
      components: { EditLink: "./src/components/EditLink.astro" },
      routeMiddleware: "./src/routeData.ts",
      customCss: [
        "@fontsource-variable/schibsted-grotesk",
        "@fontsource/spline-sans-mono",
        "./src/styles/theme.css",
      ],
      sidebar: [...menu(), { label: "Demo", link: DEMO }, { label: NUMBERS, link: ADDRESS }],
    }),
  ],
});
