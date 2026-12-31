# no-probe: a service's probe is not where Spul looks

A test runs one of your services, and Spul cannot find the probe it loads into
it. The probe is the small library that tells Spul what the service does and
when it is done. The service was not started.

## Example

```toml spul.toml
[services.api]
start = ["node", "server.js"]
runtime = "node"
port = 4801

[slices.api]
services = ["api"]

[world]
slice = "api"
```

With `SPUL_PROBE_NODE` set to a file that does not exist:

```sh
spul session new --client none --test "npm:shop::lists the orders"
```

## Why

Each runtime has a probe of its own. For the service's `runtime`, Spul uses the
path in the variable if it is set:

| Runtime | Variable | What it names |
| --- | --- | --- |
| `node` | `SPUL_PROBE_NODE` | the built `dist/probe.js` of `@spul/probe-node` |
| `python` | `SPUL_PROBE_PYTHON` | the directory that holds `spul_probe` |
| `ruby` | `SPUL_PROBE_RUBY` | the directory that holds `spul_probe.rb` |

With no variable, a Spul from npm (`@spul/test`) uses the probes that came with
it, beside the program. If they are missing, or if Spul was built from its
source, it looks in the project: for the Node.js probe in `node_modules`, and for
all three at the places a checkout of Spul has them. A Spul built from its source
looks there last. It does not look where `pip` or `gem` install packages.

## Fix

- If the variable is set, check that the path exists. A relative path starts at
  the directory of `spul.toml`.
- If Spul came from npm, install `@spul/test` again: its probes are missing.
- For Node.js, the probe is found with no variable once `@spul/probe-node` is in
  the project's `node_modules`. In a checkout of Spul, build it first:
  `npm run build -w probe/node`.
- For Python and Ruby, set the variable, unless Spul came from npm or you work in
  a checkout of Spul.
- To run the service without a probe, set `probe = false` on it in `spul.toml`.
  Spul then sees only its traffic, and cannot tell when its background work is
  done.
