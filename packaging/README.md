# The npm packages

`npm install --save-dev @spul/test` installs two packages:

- **`@spul/test`** has the TypeScript client, which tests import from it, and
  the `spul` command. The command only starts the program of the other package.
- **`@spul/<system>`**, such as `@spul/linux-x64`, has that program in `bin`.
  In `lib` it has what the program looks for beside itself: the probes for
  services in Node.js, Python and Ruby, and the live view's pages. npm picks
  the package for the system it runs on. [src/systems.ts](src/systems.ts) lists
  them.

The second one depends on `@selenium/manager`, which gets the browser and its
driver when no `SPUL_*` variable and nothing on `PATH` says where they are.

npm has names too close to `spul` to allow a package of that name, so before
the install the command is `npx @spul/test`, never `npx spul`.

All have the version and the repository's address in the root `Cargo.toml`.
`@spul/test` names every system's package, and Yarn installs none of them when
one is missing from the registry. So a release has to have them all, with
`@spul/test` published last.

## Making and trying them

```sh
npm ci
npm run build -w client/ts -w probe/node -w liveview
cargo build --release -p spul
node packaging/src/pack.ts --out /tmp/packages --program linux-x64=target/release/spul
node packaging/src/try.ts --packages /tmp/packages
```

`pack.ts` writes package files and publishes nothing. `try.ts` installs
`@spul/test` by name in a copy of [app](app), from a registry of its own that
has those files and sends for every other package to npm's. It then runs the app's test,
breaks the app, runs the test again and opens the live view.

`first.ts` times what the README promises. It makes a new app with Vite's,
Next.js' or Express' own starter and runs the README's commands in it, as they
are written there. They have five minutes to end in a passing test. Then it
breaks the app, and the failure has to name what changed:

```sh
node packaging/src/first.ts --packages /tmp/packages --app vite
```

`ci.ts` plays the workflow of [docs/ci.md](../docs/ci.md) on such an app: a push
that passes, then a pull request that breaks the app, which has to say what
changed. It takes the same options.

A `spul` built like this runs only on systems with your glibc or a newer one.
`.github/workflows/packages.yml` builds for glibc 2.28, which Node.js needs
too. It makes the packages for every system each night, and keeps them for a
week as the artifact `npm-packages`.
