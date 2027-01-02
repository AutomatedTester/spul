# The npm packages

`npm install --save-dev @spul/test` installs two packages:

- **`@spul/test`** has the TypeScript client, which tests import from it, and
  the `spul` command. The command only starts the program of the other package.
- **`@spul/<system>`**, such as `@spul/linux-x64`, has that program in `bin`.
  In `lib` it has what the program looks for beside itself: the probes for
  services in Node.js, Python and Ruby, and the live view's pages. npm picks
  the package for the system it runs on. [src/systems.ts](src/systems.ts) lists
  them.

Both depend on `@selenium/manager`, which gets the browser and its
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

## Releasing

A release is a version in the root `Cargo.toml`, such as 0.2.0. A trial of it
is 0.2.0-rc.1, which npm calls `next`: nobody gets it without asking for it.

1. In a pull request, set the version. This also moves what `CHANGELOG.md` has
   under `## Unreleased` to a section for the version, unless it is a trial:

   ```sh
   node packaging/src/version.ts 0.2.0
   ```

2. Once it is on `trunk`, rehearse. This makes the packages, tries them on every
   system, has npm do all but take them, and lists what is in the way:

   ```sh
   gh workflow run release.yml
   ```

3. Send them to npm, which keeps them where nobody can install them:

   ```sh
   gh workflow run release.yml -f stage=true
   ```

4. Approve each on npmjs.com, under Staged Packages in your account's settings,
   once all six are there, and `@spul/test` last. npm asks for your second factor. A package you reject
   is gone, and the version is still free.
5. Publish the [draft release](https://github.com/spul-dev/spul/releases) that
   the workflow made from the changelog, which makes the tag. A trial has none.

A version that npm has can't be used again, so a mistake needs a new version.
When sending stops half-way, reject what is staged, and choose "Re-run failed
jobs" on the run's page. A new run builds the packages afresh, and npm takes no
second build of a version it has.

### The first time

npm lets a workflow send only a package it knows, so a maintainer of the npm
organisation does this once, on their own machine, with npm 11.15 or newer.
First make the environment `npm` in the repository's settings on GitHub, and
let only the branch `trunk` deploy to it: otherwise a changed workflow on any
branch could send packages to wait for approval. Then:

```sh
npm login
node packaging/src/claim.ts --dry-run
node packaging/src/claim.ts
```

It publishes an empty 0.0.0 of each package npm does not know. Then it makes
`release.yml`, in the GitHub environment `npm`, each package's [trusted
publisher](https://docs.npmjs.com/trusted-publishers), which may stage a version
and not publish it. There is no token to keep. A trusted publisher that npm has
taken nothing from in two days expires, so do this on the day of the release.
To make one again, remove the old one in the package's settings on npmjs.com.
