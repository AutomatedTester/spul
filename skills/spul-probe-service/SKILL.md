---
name: spul-probe-service
description: Give a service its Spul probe, so that runs record what it does and tests wait until it is done. Use when a run says a service has no probe, when Spul refuses a check because nothing records what a service does, or when you add a Node.js, Python or Ruby service or web framework to spul.toml.
---

# Give a service its probe

Without a probe, Spul refuses checks on a service, and two runs on the same
inputs can differ. Spul loads the probe when it starts the service, here
`pricing`. It puts the service on the test's clock, and records:

| Runtime | Requests served | Queries | Jobs |
| --- | --- | --- | --- |
| Node.js 20.6 or later; 22.15 for queries and jobs of a service that uses `import` | `http` and `https`, and so Next.js, Nuxt, Express and NestJS | `pg`; ioredis and node-redis (not in a bundle) | pg-boss, BullMQ |
| Python 3.10 or later | uvicorn, gunicorn and waitress, and so Django, FastAPI and Flask; aiohttp; `http.server` | asyncpg, psycopg 3 | Celery 5.4 or later, Django's tasks in its database, Procrastinate |
| Ruby 3.3 or later | Puma, and so Rails | `pg` | Sidekiq 7 or 8; Active Job's, on Solid Queue and others |

{{only cli}}
A session lives as long as its daemon. Start one with `{{command up}}` in the
background, and add `--daemon` with its address to every command below. Start
it again after a change to `[world]` or an environment variable.
{{end}}

## Steps

1. **See what is missing.** Find a slice in `[slices]` that lists the
   service, and a test whose world names that slice (`slice` in
   `[[world.overrides]]`). A new service has neither: go to step 2. Start a
   session for that test with no browser, and ask what the service did:

   ```text
   {{call session.new {"test": "<test>", "client": "none"}}}
   {{call assert.history {"session": "<session>", "predicate": "once", "subject": {"stream": "service", "process": "service:pricing", "kind": "request", "phase": "received"}}}}
   {{call session.end {"session": "<session>"}}}
   ```

   `{{value ErrorKind invalid_params}}` with "runs without a probe" is what this
   skill fixes. With a pass or a fail, it has its probe already: go to step 4.

2. **Turn the probe on.** In `spul.toml`, set the service's `runtime`, and
   take out `probe = false`, but ask first if a comment says why it is off. For
   a new one, `{{command init --check}}` prints the tables that it can tell:

   ```toml
   [services.pricing]
   start = ["python", "-m", "pricing"] # run in dir, without a shell; it listens on PORT
   dir = "services/pricing"
   runtime = "python" # or "node" or "ruby"; "other" has no probe

   [slices.shop]
   services = ["pricing"]

   [[world.overrides]] # the tests that run on it
   tests = "<test>"
   slice = "shop"
   ```

   A job runner goes in `{{literal workers}}`, such as `[["bin/jobs"]]`, a database in
   `[databases]`. If the project had no `[world]`, its tests now reach no other
   host without a fixture or a tape: tell the person.

3. **Prove that it records.** In a new session, send it a request and ask again:

   ```text
   {{call session.new {"test": "<test>", "client": "none"}}}
   {{call http.send {"session": "<session>", "service": "pricing", "method": "GET", "path": "/<path>"}}}
   {{call assert.history {"session": "<session>", "predicate": "once", "subject": {"stream": "service", "process": "service:pricing", "kind": "request", "phase": "received", "path": "/<path>"}}}}
   {{call session.end {"session": "<session>"}}}
   ```

   `{{field assert.history outcome}}` must be `{{value Outcome pass}}`. If not, and its
   server is not in the table above, the probe cannot see its requests: check
   on the `network` stream, and tell the person. If no session starts, see
   "When the probe does not load".

4. **Look for what the probe cannot see.** Read what that session recorded,
   by the `{{field session.new run}}` its first reply gave:

   ```text
   {{call timeline.query {"run": "<run>", "streams": ["service", "clock"]}}}
   ```

   - A `clock` event `escaped` names what stays on real time. Tell the person.
   - Any other queue's job, or a message it waits on, is missing until the
     service reports it. See "Work the probe cannot see".
   - No test waits for work on a schedule that the service declares by a name
     in its `periodic = [{ name = "stock-feed", every_ms = 60000 }]`.

5. **Check that its answers are the same.** The service now runs on the
   test's clock and seeded random numbers:

   ```text
   {{call contract.check {"service": "pricing", "direction": "receiver"}}}
   ```

   `{{field contract.check findings}}` must be empty. Fix what its
   `{{field contract.check findings.line}}` names. With no tape of it, say so and go on.

6. **Run the tests it reaches.**

   ```text
   {{call test.run {"selection": "affected"}}}
   ```

   Every item must be `{{value test.run items.outcome pass}}` or
   `{{value test.run items.outcome skipped}}`. A first difference from an
   earlier run is what the probe now records, no regression. Tapes with the
   service's answers are now stale, because it is started differently. They
   still replay. Say so, and use `{{skill spul-refresh-tapes}}` if the person asks.

## When the probe does not load

| Spul says | Why | Do |
| --- | --- | --- |
| "its probe never connected" | The start command drops the variable that loads the probe: `NODE_OPTIONS` for Node.js, `PYTHONPATH` for Python, `RUBYOPT` for Ruby. `python -E` does, and so does a script that sets it again | Change `start`, or have the script add to the variable. If `start` is fine, correct or unset `SPUL_PROBE_NODE` or `SPUL_PROBE_PYTHON` |
| "needs the Node.js probe", or the Python or Ruby one | Spul cannot find its probe, or its variable names a path that does not exist (`{{command explain no-probe}}`) | Set `SPUL_PROBE_NODE` to the built `dist/probe.js`, or `SPUL_PROBE_PYTHON` or `SPUL_PROBE_RUBY` to the directory that holds `spul_probe`, where Spul starts and not in the service's `env` |
| "exited (…) before it was ready" or "as the session started" | The service or a worker failed, and its output is in the message. If that says `spul_probe` was not found, `SPUL_PROBE_RUBY` names the wrong directory. If it says a directory import is not supported, `SPUL_PROBE_NODE` names a directory and not `dist/probe.js` | Fix that first |

## Work the probe cannot see

The service says when such work starts and ends. In Node.js:

```ts
const spul = globalThis.__spulService; // undefined without Spul
const email = spul?.job("jobs", "order-email", id);
email?.queued(); // once the queueing is committed
await (email ? email.run(() => send(message)) : send(message));
const done = spul?.declare("stock-feed"); // any other work
done?.(); // when it ends
```

Python has the same in the module `spul_probe`, with `async with job(...).run():`,
and Ruby in `SpulProbe`, with `job(...).run { }`. Without Spul they don't exist,
and the job must still run: branch on Python's import, or `defined?(SpulProbe)`.

Queue and run a job in the same service, `{{literal workers}}` included, by the same queue,
kind and id. One never run keeps tests waiting. So say when one is for later,
with `queued({ due })`, Ruby's `queued(at: time)` or Python's `queued(ms)`, in
milliseconds since 1970. For one taken off its queue, call `cancelled()`.

## Never

- Set `probe = false` to get past an error, though Spul's message offers it.
- Add a sleep or a retry because a service is slow to settle. Declare its work.
- Read a `{{value ErrorKind tool_error}}` as a pass or a fail of the service.

## Done when

Steps 3, 5 and 6 pass. Report what escaped and which tapes are stale.
