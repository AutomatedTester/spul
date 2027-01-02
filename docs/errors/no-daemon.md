# no-daemon: nothing answers at the daemon's address

A command was given the address of a Spul daemon, and could not connect to it.

## Example

With no daemon running:

```sh
spul test --daemon ws://127.0.0.1:7777
```

## Why

`--daemon` makes a command use a daemon that already runs. The daemon may have
been stopped, may listen on another port, or may be on a machine that this one
cannot reach. A daemon also refuses a connection to a name other than `localhost`,
such as `ws://buildbox:7777`, and the message then says so.

## Fix

- Leave `--daemon` out. The command then starts a daemon of its own, and stops it
  at the end.
- Or start one, in another terminal, and use the address it prints:

  ```sh
  spul up
  ```
- To reach one on another machine, use that machine's IP address.
