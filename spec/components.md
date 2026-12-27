# Components

A component test mounts one component alone, with given props, in a real
browser, and drives it like any page: by role and name, with its fetches
taped, its timers on the virtual clock, and a timeline with first
divergence. The shapes are in
[`components.schema.json`](components.schema.json) and
[`protocol.schema.json`](protocol.schema.json).

## The `[components]` table

Each component a test can mount is named in `spul.toml`:

```toml
[components.outcome-badge]
module = "liveview/src/badge.ts"
export = "OutcomeBadge"
harness = "liveview/test/harness.ts"
css = ["liveview/src/style.css"]
tests = ["liveview/test/badge.component.ts"]
```

| Key | Meaning |
| --- | --- |
| `module` | The file that exports the component, relative to `spul.toml`. |
| `export` | The export's name; `default` when absent. |
| `harness` | What mounts it: `react`, `vue`, `svelte` or `angular`, which Spul has, or a module of the project's (below). |
| `wrapper` | With a harness Spul has: a module whose default export gives the component what the app around it would (below). |
| `bundler` | What compiles the harness page: `vite`, `angular` or `esbuild` (below). |
| `config` | The bundler's configuration file; the one it finds for the component's package when absent. |
| `css` | Stylesheets the harness page loads before mounting. |
| `tests` | The test files that mount this component, relative to `spul.toml`. They run, and rerun, as this component's node. |

## The harness

Spul has a harness for React, Vue, Svelte and Angular, so a project that
uses one of them names it and writes none:

```toml
[components.basket-line]
module = "src/basket/BasketLine.tsx"
export = "BasketLine"
harness = "react"
wrapper = "src/test/Providers.tsx"
```

It mounts the component as the framework's own client entry point does
(`createRoot`, `createApp`, `mount`), and an Angular one in an application
that `createApplication` makes, with `props` as its inputs before its first
render. It takes the framework from the project's own packages, and unmounts
the component the same way.
Mounted again with new props in the same session, the component starts
afresh.

Few components of a real app work with nothing around them. `wrapper` is a
module whose default export is what the app would give them: for React, Vue
and Svelte a component that renders what it is given (its `children`, its
default slot) inside the providers, router or theme it needs; for Angular an
`ApplicationConfig`, whose providers the component is started with. For Vue
it may be a plugin instead, which the harness gives to `app.use`: an object
with an `install(app)` function that is not itself a component (it has no
`setup`, `render` or `template`). That is how an app installs its stores and
its router. A project that needs more writes a harness of its own.

Any other framework, or none, has a harness module, written once per
project, that says how to mount one of its components:

```ts
export function mount(root: HTMLElement, component: unknown, props: Record<string, unknown>): void | Promise<void>;
export function unmount(root: HTMLElement): void | Promise<void>; // optional
```

`client/ts` exports this shape as `Harness`.

The build graph gains a node for each component, `component:<name>`,
which builds its harness page and runs its `tests`. Spul's
build driver compiles the component's module, the harness and everything
they import for the browser, as ES modules, with the `css` files loaded
first.

What compiles it is the project's own bundler, so a component is built as
the app builds it:

- `vite`: the project's own Vite, with its configuration, plugins and
  aliases, in production mode as `vite build` runs it, under `spul watch`
  too: a component is never tested in one mode and passed in another. Only
  what makes the page its entry is Spul's.
- `angular`: the Angular CLI's own application builder, with the project's
  build options in `angular.json`.
- `esbuild`: the repository's esbuild. TypeScript is compiled as the
  package's `tsconfig.json` says, with bare imports (`react`), JSX and CSS
  imports where the build supports them. It reads no configuration, so
  `config` with it is a tool error.

Without `bundler`, Spul takes `angular` when the component's package has an
`angular.json`, or when its `harness` is `angular` and it does not use Vite.
A library in an Angular workspace has no `angular.json` of its own: the
nearest one above the package is used, and finding none is a tool error.
Else Spul takes `vite` when the package depends on Vite or has a Vite
configuration, and `esbuild` when it does neither. The versions of the
bundler and what it loads its configuration from are inputs of the node. An
import the build cannot serve fails the build, naming it, and the mount
fails with `tool_error`. The node's hash covers the
module, the harness, the wrapper, the css, the tests, everything they import and the
tests' tapes, so an
unchanged component skips its tests, as any unchanged node does, and a
change reruns only the tests of the components it reaches.

## Mounting

`component.mount` (`ComponentMountParams`) mounts a component in a browser
session. The first mount opens the component's harness page at
`/__spul/components/<name>` on the origin the world serves the app from,
so the component's relative fetches meet the app's fixtures and its test's
tape ([world.md](world.md), "Tapes"); the
reply gives the URL. That origin is the one of the session's first
`app.open`, or `http://components.test`, which nothing serves: a test
whose tape is recorded from a real server opens the app there first. A later mount in the same session unmounts what is
there (the harness's `unmount`, or Spul empties the root when it has
none) and mounts again with the new props. When the harness page was
rebuilt since the last mount, as after a save under `spul watch`, Spul
reloads the page first, so the changed code runs. `props` must survive
JSON; callback props cannot be passed yet.

Spul records each mount on the action stream before the harness runs it
(`ComponentMountedBody`, with the next action id as its `cause`), then
answers once the page has settled, as `act.perform` does. Replay,
`session.fork` and `session.promote` treat it as an action; promotion
writes it as `session.mount(name, props)`, which is also how the client
calls it.

| When | The call fails with |
| --- | --- |
| The component is not in the table | `not_found`, whose `choices` list those that are |
| The harness page fails to build | `tool_error` |
| The harness's `mount` throws or rejects | `not_actionable`, the app's failure, with the error on the log stream |
| The session is browserless | `invalid_params` |

## Changing it

The table, the harness shape and the method change together in a contract
pull request, with the schema, the Rust types in `crates/spul-protocol`
and the TypeScript types in `client/ts`.
