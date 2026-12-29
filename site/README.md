# Spul's website

The source of <https://spul.dev>, which is not live yet: static files, made
with [Astro](https://astro.build/) and
[Starlight](https://starlight.astro.build/).

```sh
npm ci
(cd .. && npm ci && npm run build -w liveview)   # the live view that the demo shows
npm run dev        # http://localhost:4321, which follows your edits
npm run build      # dist, for any static host
npm test           # reads dist, so build first
```

| Here | What it is |
| --- | --- |
| `src/pages/index.astro` | The home page. `src/styles/home.css` is how it looks |
| `src/lib/home.ts` | What the home page says, and the files that show it is true |
| `../docs` | The guides. Each `docs/<name>.md` is the page `/docs/<name>/` |
| `src/lib/guides.ts` | What makes a page of a guide: its title, its description and its links |
| `src/lib/markdown.ts` | Each page in Markdown, at its address with `index.md` added, and `llms.txt`, which lists them ([the proposal](https://llmstxt.org)) |
| `src/pages/demo` | The demo: the live view on two recorded runs. `src/lib/demo.ts` is what it says of them |
| `demo` | Those runs, and what records them |
| `src/lib/repository.ts` | The repository's address, for every link the site has to it |
| `src/styles/theme.css` | The colours and the type, in light and in dark |
| `test` | What has to hold of every page: no dead link, nothing loaded from another site, text that stands out from its ground |

A statement on the home page names a file in this repository and words in it. A
test fails when they are gone, so change both together. A statement that is not
true yet says what it `awaits`, and `npm run ready` fails until none does: run it
before the site goes live.

A guide is read on GitHub too, so write it as plain Markdown: a `# ` heading
first, a first sentence that says what it is about, and links to files by
their path. A link to a file that is not there stops the build.

What the demo says of its runs is read from `demo/timelines`. To record them
again, after a change to what a run holds or to the checkout app:

```sh
spul build py:checkout-pricing npm:@spul/checkout npm:@spul/probe-node py:spul-probe
SPUL_BIN=$PWD/target/debug/spul node site/demo/record.ts       # not as root: it runs Postgres
```

It needs what the checkout's tests across both services need
([examples/checkout](../examples/checkout/README.md)). The build stops when a new
recording no longer shows what the page says.

`suite` holds what a reader does on the site, run by Spul in Chrome or Firefox on
the built files. It is a package of the repository's, so it needs `npm ci` at the
root. The rules for tests are in [AGENTS.md](../AGENTS.md).

`spul ci --filter npm:spul-site,npm:@spul/site-suite` builds, checks and tests it
all, as CI does.
