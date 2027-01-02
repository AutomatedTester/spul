# Spul's website

The source of <https://spul.dev>, which is not live yet: static files, made
with [Astro](https://astro.build/) and
[Starlight](https://starlight.astro.build/).

```sh
npm ci
(cd .. && npm ci && npm run build -w liveview)   # the live view that the demo shows
npm run dev        # http://localhost:4321, which follows your edits. Start it
                   # again when you add, rename or delete a guide
npm run build      # dist, for any static host
npm test           # reads dist, so build first
```

| Here | What it is |
| --- | --- |
| `src/pages/index.astro` | The home page. `src/styles/home.css` is how it looks |
| `src/lib/home.ts` | What the home page says, and the files that show it is true |
| `../docs` | The guides. Each `docs/<name>.md` is the page `/docs/<name>/`, and one in a directory, such as `docs/frameworks/next.md`, is `/docs/frameworks/next/`. `docs/coming-from-<tool>.md` is for those who have a suite in that tool, and the menu lists such guides in a part of their own |
| `../docs/errors` | What each error code means: `docs/errors/<code>.md` is the page `/errors/<code>/`, a short address that stays, so that Spul can print it. `src/pages/errors` lists them all |
| `src/lib/guides.ts` | What makes a page of a guide: its title, its description and its links |
| `src/lib/markdown.ts` | Each page in Markdown, at its address with `index.md` added, and `llms.txt`, which lists them ([the proposal](https://llmstxt.org)) |
| `src/pages/demo` | The demo: the live view on two recorded runs. `src/lib/demo.ts` is what it says of them |
| `demo` | Those runs, and what records them |
| `src/lib/repository.ts` | The repository's address, for every link the site has to it |
| `src/numbers` | The numbers page: a copy of what the nightly speed run recorded, and what the page says of it |
| `src/styles/theme.css` | The colours and the type, in light and in dark |
| `test` | What has to hold of every page: no dead link, nothing loaded from another site, text that stands out from its ground |

A statement on the home page names a file in this repository and words in it. A
test fails when they are gone, so change both together. A statement that is not
true yet says what it `awaits`, and `npm run ready` fails until none does. One
about a package names it in `onNpm`, and `npm run ready` asks npm for it. Run it
before the site goes live.

The numbers page is built from a copy of the speed records, so that a build needs
no network. `npm run numbers` takes the newest from the branch
`performance-results`: run it before the site goes live, and before each time it
is published again. Every budget in [budgets.toml](../budgets.toml) is on the
page, met or not. A new one shows up in that file's words until
`src/numbers/numbers.ts` has better ones.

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

## Publishing it

The workflow [Publish the website](../.github/workflows/site-publish.yml) is
started by hand, on `trunk`. It runs `npm run ready`, takes the newest speed
records, builds and tests the site, and puts those files on GitHub Pages. Start it
again to publish a change: a merge does not.

The repository and the domain need this once, in this order:

1. Verify `spul.dev` in the organisation's settings, under Pages, so that nobody
   else can serve a site from it.
2. In the repository's settings, under Environments, make `github-pages` if it is
   not there. Name who has to approve each time, allow only `trunk`, and do not let
   administrators bypass it. This is what keeps another branch from publishing.
3. Under Pages, choose GitHub Actions as the source, and give `spul.dev` as the
   custom domain. Without it, the site would be below `/spul/`, and its links would
   lead nowhere.
4. At the domain's DNS, add [GitHub's addresses][dns] for `spul.dev`, and a `CNAME`
   from `www` to `spul-dev.github.io`. At Cloudflare, set each to "DNS only".
5. Enforce HTTPS under Pages, once GitHub offers it. Browsers open a `.dev`
   address in no other way.

[dns]: https://docs.github.com/en/pages/configuring-a-custom-domain-for-your-github-pages-site/managing-a-custom-domain-for-your-github-pages-site
