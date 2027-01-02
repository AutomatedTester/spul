# Spul

One tool for building and testing web apps, including the services behind
them. A test never waits or retries: Spul answers once the app has settled.
When a test fails, Spul names the first thing that differs from the run that
passed.

```sh
npm install --save-dev @spul/test
npx spul init
npx spul test
```

**`@spul/test` is not on npm yet.** Until its first release,
[packaging](packaging/README.md) says how to make the packages and try them.

`spul init` finds your app, works out how to run it, and writes a first test of
something on its front page. `spul test` builds the app and runs that test in
Chrome, which Spul downloads if you have none, or in Edge or Firefox with
`SPUL_BROWSER=edge` or `SPUL_BROWSER=firefox`. Then:

- [Your first test](docs/first-test.md): what those commands did, a test that
  uses the app, and what a failure looks like.
- [Adopting Spul](docs/adopting.md): bringing in an app that has tests already.
- [Spul in CI](docs/ci.md): a GitHub Actions workflow to copy, and how to look at
  a run that failed there.
- [Frameworks](docs/frameworks.md): what CI tests Spul with, and where.
- [What Spul sends](docs/telemetry.md): no telemetry, and what does use the network.
- [Versions, and what may change](docs/versions.md), and the
  [changelog](CHANGELOG.md).

Report a security problem [privately](SECURITY.md).

Spul is said "spool". It needs Node.js 22.18 or newer, on Linux with glibc 2.28
or newer, macOS or Windows. Apps in Python and Ruby work too, with tests in their own runners.

## Working on Spul

Spul builds and tests itself. [CONTRIBUTING.md](CONTRIBUTING.md) has the
commands.

```
crates/spul/             the spul binary: daemon + CLI
crates/spul-protocol/    protocol and timeline types, checked against spec/
crates/spul-daemon/      JSON-RPC over WebSocket, sessions, mock server
crates/spul-timeline/    append-only, content-addressed run timeline
crates/spul-browser/     WebDriver BiDi driver and endpoint
crates/spul-semantic/    semantic tree and locator resolution
crates/spul-act/         actions, settling and assertions
crates/spul-build/       build driver and hashed dependency graph
docs/                    guides for teams that adopt Spul
docs/errors/             what each error code means, as `spul explain` prints it
spec/                    JSON Schemas for the protocol and the timeline
client/ts/               thin TypeScript client
probe/web/               in-page web probe
liveview/                timeline viewer (Spul's own app under test)
e2e/                     Spul's end-to-end tests
```

`cargo run -p spul -- mock-server --listen 127.0.0.1:7777` answers every
protocol method with a canned, schema-valid reply, for building clients.

## License

Spul is licensed under the [Apache License, Version 2.0](LICENSE).
