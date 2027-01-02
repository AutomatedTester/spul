# Security policy

## Reporting a problem

Please do not open a public issue. [Report it
privately](https://github.com/spul-dev/spul/security/advisories/new) on GitHub
instead, where only Spul's maintainers can read it.

Say which version of Spul, which system and which browser you use, and how to
make the problem happen. A small example helps most.

We aim to answer within a week, and to say whether we see it as a security
problem. When the fix for one is released, we publish an advisory, which names you
if you like. Please keep the problem to yourself until then, or until a date that
we agree on.

## Which versions get fixes

The newest release. Spul is before 1.0 and has no older versions that it keeps
up: see [Versions](docs/versions.md).

## What Spul trusts

It helps to know where the line is:

- **Spul runs your project's code** with your own rights, as a package manager or a
  test runner does: its build scripts, its services and its tests. Run it only on
  projects you trust. That a project's own code can do harm is not a problem in
  Spul.
- **Spul is for your own machine and your CI.** It listens on `127.0.0.1` unless
  you say otherwise. Any program that can reach the daemon can run the project's
  builds and tests, so do not put it on a network that others use.
- **Capabilities hold an agent's sessions to what you allow.** They are a ceiling
  on what Spul does for it, not a sandbox for the agent.
- **Recordings hold what your app showed and sent.** [Spul in
  CI](docs/ci.md#when-it-fails) says what is left out of them, and how to leave out
  more.

These are security problems, among others:

- A web page, or what a tested app sends, gets Spul to run commands, or to read or
  write files it should not.
- A web page from elsewhere can use the daemon, the live view or the WebDriver
  endpoint.
- A session does what its capabilities do not allow.
- A recording or a tape holds a value that [the rules for
  redaction](spec/world.md#redaction) say is left out of it.
- Spul sends something that [What Spul sends](docs/telemetry.md) does not name.

A problem in Chrome, Edge, Firefox or Selenium Manager belongs with its makers.
Tell us too if Spul makes it worse.
