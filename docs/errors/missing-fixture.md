# missing-fixture: spul.toml names a file or directory that is not there

A fixture in `spul.toml` answers requests from a file or a directory, and that
file or directory does not exist. Spul stops before it runs any test.

## Example

```toml spul.toml
[build.targets."npm:shop"]
world = true

[world.fixtures.page]
match = { url = "http://shop.test/*" }
response = { dir = "site" }
```

```json package.json
{ "name": "shop", "private": true, "scripts": { "test": "node --test" } }
```

```sh
spul test
```

## Why

`response.dir` and `response.file` are paths from the directory of `spul.toml`.
Spul reads what is there to know which tests a change reaches.

What a package builds, such as `dist`, may be missing: Spul knows that the
build writes it. It cannot know that of a directory with another name, or one
outside any package.

## Fix

- Check the path for a typo, and that it starts from the directory of
  `spul.toml`.
- If a build writes it, run the project's own build command first, such as
  `npm run build`. `spul build` stops at this error too.
- Or have the build write to a directory that Spul knows as a build's, such as
  `dist`.
