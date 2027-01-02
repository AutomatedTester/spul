# Timeline fixtures

Fixed runs, in the format of `spec/timeline.schema.json`, that the live view
displays in Spul's end-to-end tests. Fixed data keeps those tests
deterministic before the world controller exists.

## Layout

```
index.json              {"runs": [...]}: run ids, in display order
<run>/run.json          a timeline Run
<run>/events.jsonl      one timeline Event per line, seq 0, 1, 2, ... with no gaps
<run>/diverge.json      optional: the run's first divergence from its baseline (protocol DivergeResult)
blobs/<sha256 hex>      large bodies (frames), stored once under their own hash
```

The live view shows `diverge.json` when it is there; a run without one
(404) shows no divergence.

`liveview/test/fixtures.test.ts` checks all of this against the schemas.

## Runs

| Run | Outcome | What it shows |
| --- | --- | --- |
| `checkout-pass` | pass | Open, tap Checkout, type a card number, tap Pay, order confirmed |
| `checkout-fail` | fail | The same steps; the payment API answers 502 and the confirmation assertion fails |
| `login-tool-error` | tool_error | The browser disconnects during a tap: neither a pass nor a fail |
| `search-running` | running | A run still in progress |
| `runs-gated` | fail | The live view in a gated world on a virtual clock. Requests answered by a tape and a fixture, one refused, a poll answered after the clock advances 30 s, a worker timer that escaped the clock |
| `runs-from-snapshot` | pass | A run that starts from the snapshot `two-runs-one-failed`, recorded as a `snapshot.restored` action before the app opens; its state is in the blob store |
| `discount-pass` | pass | A discount applied in a checkout with two services behind it, on a virtual clock: the cart's call to pricing, pricing's query and the spans it exported, all in the tap's trace |
| `discount-fail` | fail | The same tap; the discount query returns two rows, so the total is wrong |

`discount-pass` and `discount-fail` are two runs of one test, and name it, as
runs of a suite do. The others name none, so the live view lists them by id.
`checkout-pass` and `checkout-fail` share frames, so their blobs are stored once.
`checkout-fail/diverge.json` records its first divergence from `checkout-pass`:
the payment answered 502 where the baseline's answered 200.
`discount-fail/diverge.json` is what `spul timeline diverge` answers for it
against `discount-pass`: the total on screen, and the three events behind it (`spec/diverge.md`).

## Event bodies

The timeline schema defines the network and clock bodies and leaves the
others open. These fixtures use the shapes below, which the live view
understands:

| Stream | Body |
| --- | --- |
| `action` | `{intent, locator?, url?, text?, expect?, node?, outcome, detail?}`; `intent` is a protocol intent, `open` or `assert`. Spul's own records are `{source: "spul", event, ...}`, such as `snapshot.restored` (`SnapshotRestoredBody`) |
| `tree` | `{version, root}` for a full snapshot (protocol `Node`), or `{diff}` (protocol `TreeDiff`) |
| `network` | `NetworkBody`: one step of one request (`phase` request, response, error or refused), paired by `request`, with `answered_by` in a gated world |
| `log` | `{level, source, text}` |
| `clock` | `ClockBody`: `start`, `advance` or `escaped` |
| `frame` | `{blob, media_type}` |
| `service` | `ServiceBody`: a request a service received or answered, a query or a job |
| `span` | `SpanBody`: an OpenTelemetry span a service exported |
