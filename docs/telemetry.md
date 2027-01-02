# What Spul sends

Spul has no telemetry: it sends no usage data, no crash reports and no
identifier of you or your machine, and it does not look for updates. There is
nothing to turn off. What it records stays in your project: runs in
`target/spul/`, and the tapes that you ask for in `tapes/`, for you to commit.

Some things on your machine do use the network while you work with Spul. This
page names all that we know of.

## What Spul fetches

- **A browser and its driver**, when your machine lacks one. Spul asks [Selenium
  Manager](https://www.selenium.dev/documentation/selenium_manager/), which
  downloads them from the browser's maker. Selenium Manager sends usage
  statistics by default, and Spul always starts it with `--avoid-stats`, which
  stops that. To keep it from being asked at all, set the variables that name your
  browser and its driver, such as `SPUL_CHROME` and `SPUL_CHROMEDRIVER`.
- **Your project's own dependencies**, when they are not installed. Before it
  builds or tests, Spul runs the package manager your project uses, such as npm, pip,
  uv or Bundler, which asks the registry that you set for it.

## What your app and your tests send

- **In a test with a `[world]`**, which is what `spul init` writes, requests go to
  the services, fixtures and tapes that `spul.toml` names. One to any other host
  is refused, unless you let that host through.
  [What Spul does not do](limits.md#runs-that-repeat) says what can still get past.
- **Without a `[world]`**, and under `spul record`, the app uses the network as it
  does in any browser. With `--grid`, the browser's commands go to the Selenium Grid
  that you name.
- **Your build and your unit tests** use the network as they do without Spul.
- **Recording tapes** and **`spul tapes check`** send requests to the real
  services, as that is what they are for.

## What other programs send

Spul starts programs that are not Spul. What they send is up to them and their
settings:

- **The browser.** Chrome, Edge and Firefox can contact their makers by
  themselves, for example to look for updates of their parts.
- **Your framework's tools.** Some send usage data unless you turn it off, such as
  those of [Next.js](https://nextjs.org/telemetry) and Nuxt. Spul leaves that setting
  as you have it.
- **Your coding agent.** What an agent reads through Spul, such as a page or a
  recording, goes to the service that runs its model.

## What a recording holds

A recording has what your app showed and sent, and a tape has what real services
answered. Nobody gets either unless you share it, as when [your CI keeps it](ci.md#when-it-fails) for those who can read the
repository. That page says what Spul leaves out, and how to leave out more.

## The website

Spul's website has no analytics, sets no cookies and loads nothing from other
sites. It keeps a few choices, such as light or dark, in your own browser. GitHub
Pages serves it, and [GitHub logs the IP address of each
visitor](https://docs.github.com/en/pages/getting-started-with-github-pages/what-is-github-pages#data-collection)
for security.

## When this page is wrong

If you find that Spul sends something this page does not name, that is a bug:
please [report it privately](../SECURITY.md).
