# no-baseline: there is no earlier run to compare this one with

Spul finds the first difference between a failing run and the last one that
passed. It has no run that it can use as the one that passed.

## Example

```json package.json
{ "name": "shop", "private": true, "scripts": { "test": "node --test" } }
```

A run of a whole project is not a run of one test, so nothing compares with it:

```sh
spul test
spul timeline diverge --run r-1a2c179cbddp7737-2
```

## Why

The run to compare with has to be a passing run of the same test, from the
commit this run is at or one before it. The error says which part is missing:
the run may record no test or no commit, or the test may never have passed.
A run made while a tracked file is changed records no commit. Runs are kept in
`target/spul/timelines`, in the project, so a new checkout has none.

## Fix

- Run the test where it passes, such as on the commit before your change. Then
  commit your change, and run it again. Both runs need a git checkout with no
  changed tracked files.
- Or name the run to compare with:

  ```sh
  spul timeline diverge --run <this run> --baseline <a run that passed>
  ```
