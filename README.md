# Spul

One tool for building and testing web and mobile apps, including the
services behind them. Spul, said "spool", replaces each guess a test
makes with a fact: the app says when it is settled, the tool owns time,
network and data, and every run is recorded.

Goal: Spul builds and tests Spul.

## Layout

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

## Try it

```sh
cargo run -p spul -- mock-server --listen 127.0.0.1:7777
```

The mock server answers every protocol method with a canned, schema-valid
reply. See [CONTRIBUTING.md](CONTRIBUTING.md) for how to build and test.

[docs/adopting.md](docs/adopting.md) says how an existing app takes up Spul,
one rung at a time, and
[docs/coming-from-webdriverio.md](docs/coming-from-webdriverio.md) how to move a
WebdriverIO suite. [docs/frameworks.md](docs/frameworks.md) lists the web
frameworks and versions that CI tests it with, and where.

## License

Spul is licensed under the [Apache License, Version 2.0](LICENSE).
