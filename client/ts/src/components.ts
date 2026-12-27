// The components a test can mount alone: the [components] table of
// spul.toml, mirroring spec/components.schema.json. See
// spec/components.md.

/** The harnesses Spul has, by framework. */
export type HarnessName = "react" | "vue" | "svelte" | "angular";

/** What compiles a harness page: the project's own Vite, the Angular CLI's builder, or the repository's esbuild. */
export type Bundler = "vite" | "angular" | "esbuild";

/** One component that component.mount can mount alone in a harness page. */
export interface Component {
  /** The file that exports it, relative to spul.toml. */
  module: string;
  /** The export's name; default when absent. */
  export?: string;
  /** What mounts it: a HarnessName, or a module (a path) whose mount(root, component, props) does. */
  harness: HarnessName | (string & {});
  /** For a harness Spul has: a module whose default export gives the component what the app around it would. */
  wrapper?: string;
  /** What compiles the harness page; found from the component's package when absent. */
  bundler?: Bundler;
  /** The bundler's configuration file; the one it finds when absent. */
  config?: string;
  /** Stylesheets the harness page loads before mounting. */
  css?: string[];
  /** The test files that mount it; they run, and rerun, as the component's node. */
  tests?: string[];
}

/** The [components] table, as it sits in spul.toml. */
export interface ComponentsConfig {
  components?: Record<string, Component>;
}

/** What a harness module exports: how a project's components are mounted. */
export interface Harness {
  mount(root: HTMLElement, component: unknown, props: Record<string, unknown>): void | Promise<void>;
  unmount?(root: HTMLElement): void | Promise<void>;
}
