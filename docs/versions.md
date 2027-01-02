# Versions, and what may change

Spul is before version 1.0, so parts of it will still change. This page says
which changes an update may bring, and which it may not.

## Before 1.0

- **A patch release**, such as 0.1.0 to 0.1.1, fixes things and may add to them. It
  does not change or take away anything in the list below on purpose. When it
  does by mistake, that is a bug.
- **A minor release**, such as 0.1 to 0.2, may change or take away things in the
  list. The [changelog](../CHANGELOG.md) then says what, under "Breaking changes",
  and what to do about it.

`npm install` writes a range such as `^0.1.0`, which takes patch releases and no
minor ones. So you choose when a breaking change comes.

## What this covers

- What `@spul/test` exports to your tests.
- The settings in `spul.toml`.
- The commands and options that `spul --help` lists, and their exit codes.
- The [error codes](errors), such as `no-browser`.

## What may change in any release

- **The words and layout of what Spul prints**, and of the live view. In a script,
  use exit codes and `--json`.
- **The protocol**: the messages of the daemon, the tools of `spul mcp` and what
  `--json` prints. Each is meant to last, but they still grow with what agents
  need. The changelog names any change that breaks a client.
- **The format of recordings** in `target/spul/`. Treat them as something to look at
  for a while, not as an archive. A new version may not read old ones, or may find
  no earlier pass to compare a failure with until the tests have passed once more.
- **What a test finds.** When a release settles an app better or sees more of a
  page, a test that passed by luck can fail. The changelog says so when we know of
  it.
- **Packages with other names**, such as `@spul/linux-x64`. They are parts of
  `@spul/test`, which always asks for its own version of them.

Tapes are files that you commit, so they are not in that list: a release that can
no longer read yours is a minor one, and says how to record them again.

## Browsers, Node.js and frameworks

Support for a version of Node.js, a browser or a framework can end in a minor
release, and the changelog says so. [Supported frameworks](frameworks.md) has what
CI tests now. Chrome and Firefox update by themselves, and Spul follows with patch
releases.

## From 1.0

Spul will then follow [semantic versioning](https://semver.org): only a major
release may break what this page covers. There is no date for 1.0.

Security fixes go into the newest release only. The [security
policy](../SECURITY.md) says how to report a problem.
