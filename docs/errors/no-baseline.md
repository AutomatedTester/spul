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

The error says one of two things:

- The run records no test. It is a run of the whole project, as in the example,
  and not the run of one test in it.
- No pass of its test was found that counts. A pass counts when it is on the
  same platform, in the same browser, and from the commit this run is at or one
  before it. One made on changed files counts too. A rebase or an amended
  commit leaves earlier passes on commits that are no longer before this one.

Runs are kept in `target/spul/timelines`, in the project, so a new checkout has
none.

## Fix

- If the run records no test, give `--run` the run of the test that failed.
  `spul test` names it beside the failure.
- If no pass was found, run the test where it passes, such as with your change
  taken out for a moment. Then put the change back and run it again. You do not
  have to commit in between.
- Or name the run to compare with:

  ```sh
  spul timeline diverge --run <this run> --baseline <a run that passed>
  ```
