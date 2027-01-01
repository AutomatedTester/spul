# Rules for agents working on Spul

These rules apply to every coding agent (Claude Code, Codex and others) and
to people. [CONTRIBUTING.md](CONTRIBUTING.md) has the commands that build and
test everything; read it too.

## Commits

- Every commit is authored by David (AutomatedTester). The environment
  already sets the author and committer; do not override them with
  `git -c user.*` or repo config.
- Do not add a `Co-Authored-By:` trailer for an agent: GitHub then credits
  the agent as a co-author. Say which tool helped in the message text
  instead, for example `Written with Claude Code (Claude Opus 5.5)`.
- Test first. A change is normally two commits: `test: ...` adds a test that
  fails, then `feat: ...` or `fix: ...` makes it pass. Reviewers check that
  the test fails without the change.

## Pull requests

- Keep pull requests small and against `trunk`. CI must pass before merge.
- Contract changes (`spec/` plus the matching types in
  `crates/spul-protocol` and `client/ts`) go in their own pull request, with
  nothing else in it, because all other work builds on them. The schema
  tests fail until the types match, so a schema change alone will not pass
  CI. See "The spec is the source of truth" in CONTRIBUTING.md for the order
  of steps.
- Before handing a pull request over, have an independent review agent
  review it, and push fixes for what it finds.
- Bring `trunk` into a branch only when the two conflict, or when the branch
  needs something from `trunk`, such as a fix its CI fails without or the merged
  pull request it was stacked on. Being behind is no reason: each push runs CI
  again, and the machines are shared.
- Merge `trunk` in, do not rebase, and do not force-push a branch that is under
  review.
- Stacked pull requests: before the pull request below yours merges and its
  branch is deleted, retarget yours to `trunk`. Otherwise GitHub can close
  yours when its base branch goes, and a closed pull request cannot be
  reopened onto a deleted base.

## Naming

- Do not name workstreams or phases (W0-W8, P0-P7, "phase 1") in code,
  comments, docs or package metadata. Say what the code does, or name the
  crate or package that does it. Planning docs about the phases themselves
  live outside the repository.

## Code for one platform

Put new code that only one system needs in a file of its own, whose name says
which: it ends in `_windows.rs`, `_unix.rs` (all but Windows), `_linux.rs` or
`_macos.rs` (Unix without Linux's `/proc`). The files hold the same functions,
and shared code picks one:

```rust
#[cfg_attr(windows, path = "browser/system_windows.rs")]
#[cfg_attr(not(windows), path = "browser/system_unix.rs")]
mod system;
```

Tests for one system go in its file too. Some older files still mix systems
with `cfg`: move that code out when you change it.

## Who owns what

Stay inside the paths of the area you work on. A change outside them goes
to the work on that area, or in its own pull request. This table mirrors the one in
CONTRIBUTING.md; change both together.

| Path | Area |
| --- | --- |
| `spec/`, `crates/spul-protocol` | Contracts |
| `crates/spul-daemon`, `crates/spul`, `docs/errors` | Daemon, protocol server, CLI, and what each error code means |
| `crates/spul-timeline` | Timeline store and queries |
| `crates/spul-browser` | Browser driver and BiDi endpoint |
| `crates/spul-semantic`, `probe/web` (tree) | Semantic model for web |
| `crates/spul-act`, `probe/web` (idle) | Settling, actions, assertions |
| `crates/spul-build` | Build driver and hashed graph |
| `crates/spul-process` | Ending the processes Spul started, on Windows |
| `liveview`, `client/ts`, `e2e`, `testdata` | Live view, client, e2e suite |
| `crates/spul-engine`, `.github` | Integration: the wired engine and CI |
| `crates/spul-diverge` | First divergence |
| `crates/spul-world` | World control: the gated network and tapes (`gate`, `glob`, `host`, `tape`, `network`, `drift`, and `services` between services), and browser state and device (`context`, `cookies`, `device`, `snapshot`) |
| `examples/checkout` | Reference app: a cart service in Node.js, a pricing service in Python, Postgres, a job queue, a web client and an Android app |
| `examples/shop` | The end-to-end suite of a small shop that is written in every web framework Spul supports, and what each one has to do |
| `packaging` | The npm packages people install Spul from: `@spul/test`, and one for each system with the program, the probes and the live view |
| `starters` | Spul on a project fresh from each web framework's own starter command, each night |
| `examples/shop-<stack>`, `examples/shop/stacks/<stack>` | That shop in one framework, and what runs the suite on it |
| `probe/node`, `probe/python`, `probe/ruby`, `probe/conformance` | Service probes for Node.js, Python and Ruby, and their shared conformance suite |
| `crates/spul-service` | Services: starting them, warm reset, slices and template database clones |
| `crates/spul-gaps` | Changed code no test checks: corrupting functions in a copy of the repository |
| `crates/spul-bench`, `budgets.toml` | Speed: the budgets Spul keeps to, and what measures them |
| `crates/spul-mcp` | MCP server: one tool per protocol method |
| `site` | The website: its pages, how it looks and its tests. The guides it shows are in `docs/` |
| `skills`, `crates/spul-skills` | Agent skills: the skills, subagents and AGENTS.md block Spul ships, and what checks and writes them out |
| `.agents`, `.claude`, the block in `AGENTS.md` | Written by `spul init` from `skills`: change them there, then run it again |

## Running Spul on itself

The block at the end of this file and the skills it names are the ones Spul
ships to every project. Here, `spul` is the one you build:

```sh
cargo build -p spul
export PATH="$PWD/target/debug:$PATH" SPUL_BIN="$PWD/target/debug/spul"
```

Start your agent from that shell: the subagents in `.claude/agents` run
`spul` too. Build it again after you change Spul. When Spul itself is what is broken,
or you want one crate's tests as you write them, the `cargo` and `npm`
commands in CONTRIBUTING.md are fine here.

A test promoted from a session on the live view does not go into `e2e/suite/`
as it is: that suite also runs without a daemon, and has the rules below.
Write the test there by hand, with the promoted one as the draft.

## End-to-end suite (`e2e/`)

See [e2e/README.md](e2e/README.md) for how to run it.

- Find elements by role and accessible name only, never by CSS selector,
  XPath, test id or test handle.
- No sleeps, waits, retries or polling. Spul tells the test when the app is
  settled. `e2e/src/lint.ts` enforces this for `e2e/suite/` and the helpers
  every suite file imports (`src/liveview.ts`, `src/harness.ts`); run it with
  `npm run lint -w e2e`.
- Every suite file opens with a `// @live <dependency>: <why>` header that
  names its one live dependency, for example `// @live spul-daemon: ...`.
  The lint checks for it.
- Suite files take `test` from `e2e/src/harness.ts`, not `node:test`.
- A tool error (`SpulToolError`, or a daemon error of kind `tool_error`,
  `not_implemented`, `not_idle` or `capability_denied`) is never a pass or
  a fail. The harness reports it as a TODO. Every other error is the app's and fails the test:
  locator errors (`not_found`, `ambiguous`), `not_actionable`, and failed
  actions or assertions (`SpulFailure`).

<!-- spul:begin -->
<!-- Spul writes this block and edits inside it are replaced. Put your own rules outside it. -->
## Testing with Spul

This project builds and tests with Spul.

- Run tests with `spul test run --selection affected --json`, never with the
  test runner itself. Build with `spul build run --json`.
- Find elements by role and accessible name only: no CSS selectors, XPath or
  test ids.
- Never add a sleep, a wait, a retry or polling to a test. Spul answers once
  the app has settled.
- A test that fails is not run again to see if it passes. Its first
  divergence is the bug report: `spul timeline diverge`.
- `tool_error`, `not_implemented`,
  `not_idle` and `capability_denied`
  mean that Spul could not tell. Report them as that, never as a pass or a
  fail.
- Do not raise a session's capabilities, record tapes or accept one unless a
  person asked.

Spul's skills, whose names start with `spul-`, say how to do each job. Read
the one that fits before you start.
<!-- spul:end -->
