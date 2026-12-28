---
name: spul-test-component
description: Write a test that mounts one UI component alone in a real browser with Spul and drives it by role and name. Use when a change adds or touches one component.
---

# Test a component

A component test mounts one component with the props you give it, in a real
browser, with no app around it. It is the cheapest test that still clicks and
renders for real. Use it for what the component does by itself. For what the
page around it does, test the page.

{{only cli}}
A session lives in a daemon, and a command without `--daemon` starts one that
ends with it. So first run `{{command up --listen 127.0.0.1:0}}` in the
background, and add `--daemon` with the address it prints to every command
below. Stop it when you are done.

{{end}}
## Steps

1. **Declare it.** Skip this if `spul.toml` already names the component under
   `[components]`. Otherwise add it, with paths relative to `spul.toml`. The
   file also needs a `[world]` table whose network is not `"open"`:

   ```toml
   [components.quantity]
   module = "web/src/Quantity.tsx"      # the file that exports it
   export = "Quantity"                  # leave out for the default export
   harness = "react"                    # or "vue", "svelte" or "angular"
   wrapper = "web/test/Providers.tsx"   # optional: what the app puts around it
   css = ["web/src/style.css"]          # optional

   [build.targets."component:quantity"]
   world = true                         # test it again when [world] changes
   ```

   Spul builds it with its package's Vite or Angular CLI, or else with the
   `esbuild` at the root, which can't read `.vue` or `.svelte`. Is Vite there only
   through Vitest, as in many Next.js apps? Set `bundler = "vite"`, and `config`
   to Vitest's. A component that needs a router, a store or a theme needs a
   `wrapper`: a module whose default export is a component that renders its
   children (React, Vue, Svelte), a plugin (Vue) or an `ApplicationConfig`
   (Angular), with the app's own providers. Without a framework, `harness` is a
   module of the project's, there is no `wrapper`, and it does this,
   with an `unmount(root)` beside it for another framework:

   ```ts
   export function mount(root: HTMLElement, component: unknown, props: Record<string, unknown>): void {
     root.append((component as (props: Record<string, unknown>) => HTMLElement)(props));
   }
   ```

2. **Mount it.** Start a session, mount the component with props that put it in
   the state the change is about, and read what is there:

   ```sh
   {{call session.new}}
   {{call component.mount {"session": "<session>", "component": "quantity", "props": {"name": "Enamel mug", "value": 1, "max": 2}}}}
   {{call tree.get {"session": "<session>"}}}
   ```

   If mounting fails, read the message. By `{{field Error data.kind}}`:

   - `{{value ErrorKind not_found}}`: the name is not in `[components]`.
     `{{field Error data.choices}}` lists those that are.
   - `{{value ErrorKind tool_error}}`: there is no page to mount in: a file did
     not compile, an import was not found, or `[world]` or the browser is
     missing. Fix what it names, or report it.
   - `{{value ErrorKind not_actionable}}`: no such `export`, which is a mistake
     in `spul.toml`, or the harness or the component threw. If it was the
     component, that is a bug in it, or props it cannot take.

3. **Drive it.** Act by role and name, and assert what the component is for:

   ```sh
   {{call act.perform {"session": "<session>", "intent": "tap", "locator": {"role": "button", "name": "One more"}}}}
   {{call assert.state {"session": "<session>", "locator": {"role": "button", "name": "One more"}, "expect": {"enabled": false}}}}
   ```

   For another state, `{{tool component.mount}}` again in the same session with
   other props: the component starts afresh. If an element has no role or name
   to find it by, neither can a person using a screen reader: fix the component.
   Call `{{tool session.end}}` when you know the steps.

4. **Write the test.** Write the same steps in a file of its own, one test for
   each thing the component does:

   ```ts
   // @live spul-daemon: mounts the component in a real browser.
   import { expect, promoted } from "@spul/client";

   const title = "stops at the most the shop has";
   promoted(title, async (session) => {
     await session.mount("quantity", { name: "Enamel mug", value: 1, max: 2 });
     await session.app.button("One more").tap();
     await expect(session.app.status("2 Enamel mug")).toBeVisible();
     await expect(session.app.button("One more")).toBeDisabled();
   }, { test: `component:quantity::${title}` });
   ```

   Then list the file in the component's table, or Spul never runs it:

   ```toml
   tests = ["web/test/quantity.component.ts"]
   ```

   Keep the `component:<name>::<title>` form: it ties the run to this
   component, so that a later failure has a baseline. If the project already
   has a helper for component tests, use that. Do not use
   `{{tool session.promote}}` here: it writes tests for a package's suite, not
   for a component.

5. **Run it.** Tests are skipped while nothing they use has changed:

   ```sh
   {{call test.run {"selection": "affected", "filter": "component:quantity"}}}
   ```

   Every test you wrote must be in `{{field test.run items}}` with the outcome
   `{{value test.run items.outcome pass}}`. One that is missing is not listed in
   `tests`. One that is skipped with a tool error as its reason has not run: fix
   the cause and run it again.

6. **See it fail.** Break what the test is about in the component, such as its
   limit, and call `{{tool test.run}}` as in step 5. The test must be
   `{{value test.run items.outcome fail}}`. If it passes, it checks too little:
   go back to step 3. Put the code back and run it once more. It must pass.

## What a component test cannot do

- Props go over the wire as JSON, so a callback cannot be passed. Assert what
  the component shows or requests. Test what its parent does with a callback
  on the page.
- Only `[world]`'s fixtures and the test's own tape answer a request the
  component makes. The tape and any overrides go by the test's name, so to have
  them in step 2, start the session with `{{param session.new test}}` set to it.
  To record a tape, the test must open the app with `session.open` before it
  mounts: with no page open, the component is served from an address where no
  server answers.
- If you cannot edit files, do steps 2 and 3 with a component that is declared,
  and report the steps and the test to add.

## Never

- Never find an element by CSS, XPath or test id, and never add a sleep, a wait
  or a retry. Every call answers once the component has settled.
- Never mount it in a simulated DOM to get around a tool error. Report the
  tool error: it is neither a pass nor a fail.
- Never reach into the component's state. Assert what a person perceives.
