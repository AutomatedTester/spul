# no-tests: Spul found no tests to run

The run checked nothing, so it is neither a pass nor a fail.

## Example

```json package.json
{ "name": "shop", "private": true }
```

```sh
spul test
```

## Why

Spul runs the tests that each project already has:

| Project | What Spul runs |
| --- | --- |
| JavaScript | the `test` script in `package.json`, or `test:unit` |
| Cargo | the workspace's tests |
| Python | pytest, or `manage.py test` |
| Ruby | Minitest tests and RSpec examples |

It looks for projects in the directory of `spul.toml`, or in the current
directory when there is no `spul.toml`.

## Fix

- In a JavaScript project, add a `test` script to `package.json`, such as
  `"test": "node --test"`.
- Check that you are in the project's directory, and that `spul.toml` is at its
  root.
- With `--filter`, check that what it names has tests.
- With `--name`, the error says which tests have the closest names. The text has to
  be in the name as it is written, capitals included. A test that another one makes
  with `t.test()` runs by its whole name only, such as `my-app::pays > by card`.
- With a file, check that the `test` script runs that file.
- `--last-failed` finds nothing when no test failed the last time it ran.
