# The skills contract

Spul ships instructions for the agents of a project that uses it: skills,
subagents, and a block in the project's AGENTS.md. This file fixes how their
sources are written, what they turn into, and what `spul init` may touch.
The shapes are in [`skills.schema.json`](skills.schema.json); the names below
are its `$defs`. The protocol they teach is in [`agents.md`](agents.md).

## What there is

The sources live in `skills/`, and the `spul` binary carries them:

| Source | What it is | What it becomes |
| --- | --- | --- |
| `skills/<name>/SKILL.md` | A skill, in the [Agent Skills](https://agentskills.io/specification.md) format | A skill folder, and an MCP prompt |
| `skills/subagents/<name>.toml` | A subagent (`Subagent`) | A subagent file, for a host that can hold it to its capabilities |
| `skills/agents-block.md` | The rules every agent in the project follows | The block in AGENTS.md |

| Skill | An agent uses it when |
| --- | --- |
| `spul-run-tests` | it runs any test, or meets a tool error |
| `spul-record-suite` | a person asks to see what their WebdriverIO, Selenium or Cypress tests do |
| `spul-read-divergence` | a test went red, or its run changed on the same inputs |
| `spul-close-gap` | a change leaves something no test checks |
| `spul-refresh-tapes` | a tape is missing or stale, or a request was refused |
| `spul-test-component` | a change touches one UI component |
| `spul-probe-service` | a service in a slice runs without a probe |
| `spul-set-up-ci` | a person asks to run Spul in CI |
| `spul-move-from-webdriverio` | a person asks to move WebdriverIO tests to Spul |
| `spul-move-from-playwright` | a person asks to move Playwright tests to Spul |

A skill's source is front matter (`SkillHeader`: `name` and `description`,
each on a line of its own, its value the rest of the line as it is) and a
Markdown body. The name is the folder's. A description, a subagent's too,
holds no references and no name that would need one.
Rendered, the whole file is at most 150 lines, and the block with its
markers at most 40.

## References

A source never writes the name of a method, param, field or value of the
protocol itself. It writes a reference, which is checked against
[`protocol.schema.json`](protocol.schema.json) and written out for one of two
targets: `cli`, for an agent with a shell, or `mcp`, for one with
`spul mcp`'s tools.

| Reference | On `cli` | On `mcp` |
| --- | --- | --- |
| `{{tool session.fork}}` | `spul session fork` | `session_fork` |
| `{{param session.fork seq}}` | `--seq` | `seq` |
| `{{call session.fork {"run": "r-1", "seq": "<seq>"}}}` | `spul session fork --run r-1 --seq <seq> --json` | `session_fork {"run":"r-1","seq":<seq>}` |
| `{{field timeline.diverge first.causes}}` | `first.causes` | `first.causes` |
| `{{value Capability fork}}` | `fork` | `fork` |
| `{{value test.run selection affected}}` | `affected` | `affected` |
| `{{command tapes check}}` | `spul tapes check` | `spul tapes check` |
| `{{skill spul-close-gap}}` | `spul-close-gap` | `spul-close-gap` |
| `{{literal name}}` | `name` | `name` |

- `tool` names a method.
- `param` is a param of a method. One inside another param is a path, such
  as `{{param act.perform locator.role}}`, and reads as that path on both
  targets, since only a top-level param is an option.
- `call` is a whole call: a method, then one JSON object, then `}}`, with
  spaces or line breaks between them. The object may be left out for a call
  with no params. It is read as JSON, so a `}}` inside it ends nothing. It
  must be valid against the method's params definition, except that a string
  that is all `<word>` stands for a value of any type and is written out
  bare. Params are written out in name order. On `cli` each is an option,
  quoted for a shell where it needs it, and `--json` comes last, so that the
  reply has the fields a skill names.
- `field` is a path into a method's result, or into a definition of the
  schema: `{{field Error data.next}}`. A path goes through objects, through
  the items of arrays and through every branch of a combinator.
- `value` is a value of an enum or a constant: of a definition
  (`{{value ErrorKind not_found}}`), or of a path in a method's params or
  result (`{{value test.run selection affected}}`).
- `command` is a command of the CLI that is no method, with any arguments
  and options: `{{command gaps --unverified}}`, `{{command query <run>}}`.
  Its name and options are checked against the CLI's own definition. It
  reads the same on both targets, so on `mcp` it is something to tell a
  person.
- `skill` names another skill in `skills/`.
- `literal` is a word that only looks like one of Spul's names, such as a
  key of `spul.toml` that is spelled as a param is. It is not checked.

A part for one target only stands between a line that is just `{{only cli}}`
or `{{only mcp}}` and a line that is just `{{end}}`. They do not nest.

Every other `{{` is an error. So is a name written out where a reference
belongs:

- a method (`session.fork`), its tool (`session_fork`) or its command
  (`spul session fork`), in prose, code spans and checked blocks;
- as the whole of a code span: a param (`max_bytes`), its option
  (`--max-bytes`), or a value of `Capability`, `ErrorKind` or `GapList`;
- in a code span or a checked block: any other command that starts with
  `spul`.

A fenced block is checked when it has no language or is `sh`, `bash`,
`shell`, `console`, `json` or `text`. One in any other language (such as
`ts`, `python` or `toml`) is that language's code, where `session.end()` is
the client's, and only its references are expanded.

So renaming a method or a param in the schema fails the build until each
skill that uses it follows. A field, or a value of another enum, is held to
the schema only where a skill writes it as a reference, which it should.

## Skill files and prompts

A skill folder is written for `cli`, since every agent that reads one has a
shell. Its front matter gains `license`, its strings are quoted as YAML
needs, and its first line is the mark.

The mark is how `spul init` knows a file is still as Spul wrote it. In a
skill file and in a subagent file it is the first line of the front matter:

```yaml
# spul:generated sha256:<hex>
```

The hash is of the file's bytes without that line, with each CRLF read as LF.

`spul mcp` serves every skill as an MCP prompt, written for `mcp`: the
prompt's name is the skill's, its description the skill's, it takes no
arguments, and `prompts/get` answers with the body as one user message. An
unknown name is JSON-RPC's invalid params (-32602). The server declares the
`prompts` capability without `listChanged`.

## Subagents

| Subagent | Job | `capabilities` | `started_by` |
| --- | --- | --- | --- |
| `spul-flake-investigator` | Say why a run changed on the same inputs | `fork` | `agent` |
| `spul-gap-closer` | Turn what a change left untested into promoted tests | `fork`, `promote` | `agent` |
| `spul-tape-refresher` | Record again the tapes a person asked for | `record`, `pass_through` | `person` |

A subagent is held twice. Its host allows it only the tools of its `methods`
and reading files: no shell, no editing, and no tool of another MCP server.
And its `spul mcp` runs its own daemon under a ceiling of its
`capabilities`, so a host that ignores the first list still cannot have a
session do more. For this `spul mcp` takes two options of `spul up`:

- `--capabilities LIST`: the most any session may be granted;
- `--record-tapes`: the daemon records tapes, for a subagent with
  `record_tapes`.

Both are about the daemon `spul mcp` starts, so either one together with
`--daemon` is a bad request (exit code 2). The MCP server itself still only
forwards. That daemon sets `SPUL_URL` to its own address for the test
scripts it runs, replacing one it inherited, as `spul up` does, so the
sessions a test opens there are under the same ceiling and record when it
records. Daemons its test scripts start inherit both.

The rendered file names that server after the subagent, never `spul`: a
host may let a subagent inherit a server the project already has, and under
the same name the uncapped one could win. It carries its skills written out
for `mcp` rather than naming the skill files, which are for a shell.

A subagent is written only for a host whose subagent files can start an MCP
server of their own. On any other it would run with its parent's
server and no ceiling, so `spul init` leaves it out and says so.

The ceiling has limits, and a subagent's `methods` leave out what its job
does not need because of them:

- It holds sessions, not the project's own commands. `test.run`,
  `build.run`, a session's services and the `unverified` list of
  `graph.gaps` run those as the user, and the last runs code broken on
  purpose. The gap closer asks for `unverified` only when a person did.
- A suite that starts a daemon of its own, rather than using the one at
  `SPUL_URL`, is held and recorded only through `SPUL_CAPABILITIES` and
  `SPUL_RECORD_TAPES`, which its daemon inherits (see "Capabilities" in
  [`agents.md`](agents.md)). One that clears them, or whose harness opens
  its app where nothing real answers, records nothing useful. The tape
  refresher then says so, with the suite's own way to record if the
  project's instructions name one.
- `started_by` is an instruction in the description, which no daemon can
  enforce.

A world on a real clock or an open network needs more than `fork` (see
"Capabilities" in [`agents.md`](agents.md)). There the first two subagents
are answered with `capability_denied`, which they report and do not work
around.

## `spul init`

`spul init` writes these at the root of the repository it runs in, the
directory every other command works on:

| `--agents` | Written | By default |
| --- | --- | --- |
| `agents` | Skills in `.agents/skills/` | always |
| `claude` | Skills in `.claude/skills/`, subagents in `.claude/agents/`, and a pointer in `CLAUDE.md` if that file exists | where `.claude/` exists |

`--agents` takes a comma-separated list and replaces the default. The block
in `AGENTS.md` is written whichever is chosen. What belongs to a choice not
made is not touched, even if an earlier run wrote it.

- **The block** is the lines from `<!-- spul:begin -->` to
  `<!-- spul:end -->` (`BlockMarkers`), each a whole line. A file without
  one has it added at the end; a missing `AGENTS.md` is created; a file with
  one has only that block replaced, edits inside it included, which its
  first line says. Every byte outside the markers stays as it was. The
  block's lines end as the file's do.
- **The pointer** in `CLAUDE.md` is a block with the same markers holding
  `@AGENTS.md`. It is left out where the file has that line outside the
  block, or where `CLAUDE.md` and `AGENTS.md` are the same file through a
  link.
- **A skill or subagent file** is written where there is none, or over one
  whose mark still matches. One with no mark, or changed since Spul wrote
  it, is a person's: it is kept and named in the output, and that is no
  error. Deleting it brings Spul's back.
- **One Spul no longer ships** is removed if its mark still matches, and
  its folder if that leaves it empty. No other file is removed.
- **An error** (exit code 2) is a file with one marker and not the other,
  with the two out of order, or with more than one pair, and any path that
  leads out of the repository through a link. Then nothing is written
  anywhere.
- **Running it again** changes nothing.
- **`--check`** writes nothing, lists what would change and exits 1 if
  anything would. An error is still 2.

### Web frameworks

`spul init` also looks for the web apps in the repository and says which
framework each is written in: Next.js, Nuxt, React, Vue or Svelte with Vite,
Angular, NestJS, Express, Django, FastAPI, Flask or Rails. It reads the
project's own files alone, and runs nothing but what "A first test" says. For an
app that `spul.toml` does not name, it has tables:

| App | Tables |
| --- | --- |
| One a server renders or answers for | A service with its start command and workers, the Postgres database it uses with the command that migrates it, and a slice of the services found, unless `[world]` runs a slice already, which a comment then says to add them to |
| A build that a static host serves | A fixture with `dir` ([world.md](world.md)), whose `except` is what the project's development server sends to a back end |

`spul.toml` names an app when a service, or the command that builds a
database, runs in its directory, or a fixture serves a directory in it.

- **What it cannot tell** is a comment in those tables, such as a variable the
  project's `.env.example` asks for. It never writes that file's values.
- **An app it cannot tell how to run** is named in the output, with the
  reason, and gets no tables.
- **A repository with no `spul.toml`** gets one with these tables, and what "A
  first test" says.
- **A `spul.toml` that is there is not touched**, unless `--config` is given:
  the tables are printed. With it they are added at the end of the file. Every
  byte already in it stays as it was. A file that would not be valid with them
  is an error, as above. Without `--config`, one that cannot be read is said to
  be, and is no error.
- **`--check`** counts these tables as a change where there is no `spul.toml`,
  and otherwise only with `--config`.

### A first test

The run that writes a repository's first `spul.toml` also readies it for
`spul test`, so that a person has a passing test before they have read
anything. A later run does none of this.

- **`.gitignore`** at the root gets the line `target/spul/`, where Spul keeps
  what it records, unless a line of it covers that already. A missing file is
  created only where the root is that of a git repository.
- **One test**, `e2e/first.test.ts` in the app's directory, or `.mts` where the
  package's files are CommonJS. It is `.js` or `.mjs` in a project without
  TypeScript, or whose `tsconfig.json` may build a file in `e2e/` into the app.
  It opens the app and checks one thing that its front page shows. To find that,
  `spul init` builds the repository and opens the app in a browser, as a test
  does, and may download one. It takes the first visible heading whose name no
  other heading has, or else such a button or link. If the app cannot be built
  or opened, answers with an error status, or shows none of these, the test only
  opens it, and the output says why.
- **A `test` script** in the app's `package.json`, which runs the tests in
  `e2e/` with Node.js's own test runner, one file after another, as each starts
  the app's services on the same ports. It takes the place of the one that
  `npm init` writes, which only fails. The rest of the file stays as it was,
  byte for byte.
- **For one app:** the first found that can have both, of those that run on
  Node.js or are built with it. One that is all pages goes before a server that
  may have none, which is one in Express or NestJS.
- **Neither is written** where the package has a `test` or `test:unit` script of
  its own, which is what `test.run` runs, where there is an `e2e/` with anything
  in it, where Spul runs no scripts of the package, or where `tsconfig.json`
  would build JavaScript in `e2e/` into the app. The output says why, and what
  to do.
- **Where only the package `@spul/test` is missing**, which the test imports, from the
  app's `package.json` and the root's, `spul.toml` and `.gitignore` wait too, so
  that the next run can do all of it. The output says what to install. With
  `--config` or `--no-test` they are written at once, and no test.
- **`--no-test`** leaves out the script and the test, so that nothing is built,
  opened or downloaded.
- **`--check`** names the files that would be written, and builds and opens
  nothing.

## Changing it

The reference forms, the shapes, the options and what `spul init` may touch
change only in a contract pull request, with the schema, the Rust types in
`crates/spul-protocol` and the TypeScript types in `client/ts` together. A
skill's words are not part of the contract.
