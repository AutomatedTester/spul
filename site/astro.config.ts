import { unified } from "@astrojs/markdown-remark";
import starlight from "@astrojs/starlight";
import { defineConfig } from "astro/config";
import { guides, guideSlugs, isElsewhere } from "./src/lib/guides.ts";
import { BRANCH, REPOSITORY } from "./src/lib/repository.ts";

export default defineConfig({
  site: "https://spul.dev",
  trailingSlash: "always",
  // Straight quotes and "--" stay as they are typed: they are in commands.
  markdown: { processor: unified({ remarkPlugins: [guides], smartypants: false }) },
  // The pages' files are named from the repository's root, which would have
  // the development server watch all of it, build output too.
  vite: { server: { watch: { ignored: isElsewhere } } },
  integrations: [
    starlight({
      title: "spul",
      description: "One tool for building and testing web apps, including the services behind them.",
      logo: { src: "./src/assets/mark.svg", alt: "" },
      favicon: "/favicon.svg",
      social: [{ icon: "github", label: "GitHub", href: REPOSITORY }],
      editLink: { baseUrl: `${REPOSITORY}/edit/${BRANCH}/site/` },
      customCss: [
        "@fontsource-variable/schibsted-grotesk",
        "@fontsource/spline-sans-mono",
        "./src/styles/theme.css",
      ],
      sidebar: [{ label: "Guides", items: guideSlugs().map((slug) => ({ slug })) }],
    }),
  ],
});
