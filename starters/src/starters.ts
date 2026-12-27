/**
 * What each framework tells people to run to start a project, with the version
 * of its starter, and what Spul finds in the project that comes out.
 *
 * Only the starters have fixed versions. What they install is the newest their
 * manifests allow, as it is for anyone who runs them.
 */

/** The JavaScript package managers, in the versions the projects are made with. */
export const managers = { npm: undefined, pnpm: "12.31.0", yarn: "1.22.22" } as const;
export type Manager = keyof typeof managers;

export interface Starter {
  framework: string;
  /** The package managers its projects are made with, one after another. */
  managers?: readonly Manager[];
  /** The commands, in an empty directory: they make the project in `app`. */
  create: (manager: Manager) => string[][];
  /** The commands its instructions give next, in the project itself. */
  then?: (manager: Manager) => string[][];
  /** The target Spul builds. */
  target: string;
  /** The names of all its tests, or why it has none. */
  tests: readonly string[] | { none: string };
  /** Its build and tests without Spul, which run only to say whose failure it is. */
  own: (manager: Manager) => { build?: string[]; test?: string[] };
}

const all = ["npm", "pnpm", "yarn"] as const;

/**
 * `create-vite` as each package manager spells it. npm needs `--` in front of
 * what is not its own. Yarn 1 cannot run a given version of a starter, so npm
 * does.
 */
const viteTemplate = (template: string) => (manager: Manager) => {
  const flags = ["app", "--template", template, "--no-interactive"];
  return [
    manager === "pnpm"
      ? ["pnpm", "create", "vite@9.4.2", ...flags]
      : ["npm", "create", "--yes", "vite@9.4.2", "--", ...flags],
  ];
};
const install = (manager: Manager) => [[manager, "install"]];
const scripts = (test?: string) => (manager: Manager) => ({
  build: [manager, "run", "build"],
  ...(test && { test: [manager, "run", test] }),
});
const viteHasNone = { none: "create-vite's templates have no test script" };

export const starters: Record<string, Starter> = {
  "vite-react": {
    framework: "React, by create-vite",
    managers: all,
    create: viteTemplate("react-ts"),
    then: install,
    target: "npm:app",
    tests: viteHasNone,
    own: scripts(),
  },
  "vite-vue": {
    framework: "Vue, by create-vite",
    managers: all,
    create: viteTemplate("vue-ts"),
    then: install,
    target: "npm:app",
    tests: viteHasNone,
    own: scripts(),
  },
  "vite-svelte": {
    framework: "Svelte, by create-vite",
    managers: all,
    create: viteTemplate("svelte-ts"),
    then: install,
    target: "npm:app",
    tests: viteHasNone,
    own: scripts(),
  },
  vue: {
    framework: "Vue, by create-vue",
    managers: all,
    create: () => [["npm", "create", "--yes", "vue@3.20261210.1", "--", "app", "--ts", "--router", "--pinia", "--vitest"]],
    then: install,
    target: "npm:app",
    tests: ["app::src/components/__tests__/HelloWorld.spec.ts > HelloWorld > renders properly"],
    own: scripts("test:unit"),
  },
  sveltekit: {
    framework: "SvelteKit",
    managers: all,
    create: (manager) => [
      ["npx", "--yes", "sv@1.12.1", "create", "app", "--template", "minimal", "--types", "ts", "--add", "vitest=usages:unit", "--install", manager],
    ],
    target: "npm:app",
    tests: ["app::src/lib/vitest-examples/greet.spec.ts > greet > returns a greeting"],
    own: scripts("test"),
  },
  next: {
    framework: "Next.js",
    managers: all,
    create: (manager) => [["npx", "--yes", "create-next-app@16.5.3", "app", "--yes", `--use-${manager}`]],
    target: "npm:app",
    tests: { none: "create-next-app adds no test runner" },
    own: scripts(),
  },
  nuxt: {
    framework: "Nuxt",
    managers: all,
    create: (manager) => [
      ["npm", "create", "--yes", "nuxt@4.2.0", "--", "app", "--template", "minimal", `--packageManager=${manager}`, "--gitInit", "--modules="],
    ],
    target: "npm:app",
    tests: { none: "create-nuxt adds no test runner" },
    own: scripts(),
  },
  angular: {
    framework: "Angular",
    managers: all,
    create: (manager) => [["npx", "--yes", "@angular/cli@22.3.2", "new", "app", "--defaults", "--package-manager", manager]],
    target: "npm:app",
    tests: ["app::src/app/app.spec.ts > App > should create the app", "app::src/app/app.spec.ts > App > should render title"],
    own: scripts("test"),
  },
  nest: {
    framework: "NestJS",
    managers: all,
    create: (manager) => [["npx", "--yes", "@nestjs/cli@12.1.0", "new", "app", "--no-interactive", "--package-manager", manager]],
    target: "npm:app",
    tests: ["app::src/app.controller.spec.ts > AppController > root > should return \"Hello World!\""],
    own: scripts("test"),
  },
  rails: {
    framework: "Rails",
    create: () => [
      ["gem", "install", "rails", "--version", "8.1.4.1", "--no-document"],
      ["rails", "_8.1.4.1_", "new", "app"],
    ],
    target: "rb:app",
    tests: { none: "rails new writes no test: its generators do, with what they generate" },
    own: () => ({ build: ["bundle", "install"] }),
  },
  // The guide's next step, for tests that are Rails' own.
  "rails-scaffold": {
    framework: "Rails, with a scaffold",
    create: () => [
      ["gem", "install", "rails", "--version", "8.1.4.1", "--no-document"],
      ["rails", "_8.1.4.1_", "new", "app"],
    ],
    then: () => [
      ["ruby", "bin/rails", "generate", "scaffold", "Product", "name:string"],
      ["ruby", "bin/rails", "db:migrate"],
    ],
    target: "rb:app",
    tests: [
      "create_product", "destroy_product", "get_edit", "get_index", "get_new", "show_product", "update_product",
    ].map((what) => `app::ProductsControllerTest#test_should_${what}`),
    own: () => ({ build: ["bundle", "install"], test: ["ruby", "bin/rails", "test"] }),
  },
  // startproject writes no build file. uv's is the one people add it with.
  django: {
    framework: "Django",
    create: () => [["uv", "init", "--bare", "app"]],
    then: () => [
      ["uv", "add", "django==6.1.4"],
      ["uv", "run", "django-admin", "startproject", "mysite", "."],
    ],
    target: "py:app",
    tests: { none: "startproject writes no test" },
    own: () => ({ build: ["uv", "sync", "--locked"] }),
  },
  // From the makers of FastAPI. What it writes is what FastAPI's tutorial has
  // people do by hand: uv init, uv add "fastapi[standard]" and a main.py.
  fastapi: {
    framework: "FastAPI, by fastapi-new",
    create: () => [["uvx", "fastapi-new@0.0.10", "app"]],
    target: "py:app",
    tests: { none: "fastapi-new writes no test" },
    own: () => ({ build: ["uv", "sync", "--locked"] }),
  },
};
