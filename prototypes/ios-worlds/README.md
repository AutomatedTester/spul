# Can two simulators on one Mac have two worlds?

A throwaway experiment. It stays on its branch and is never merged.

Simulators share the Mac's network, so a proxy around the device cannot tell
two of them apart. Here a library inside the app routes what it asks for.

`Worlds.swift` is an app with nothing of Spul in it. It asks one address,
`https://shop.test`, who it is, in each way an app can: URL sessions of each
kind, a background download, web sockets, pictures, sound, web views with
what their pages ask for, Apple's network connections, older stream calls,
and plain sockets. `server.py` answers with the name of a world: `A`, `B`, or
`REAL` for the server that is reached when nothing routes a request.
`route.m` is the stand-in for the probe.

`run.py` starts two simulators, each trusting its own world's certificate
authority, one after the other, and runs the app in both at the same time.
With `alone` there is one simulator at a time, for a Mac that cannot be relied
on to start two: it shows where requests go, and not that two can run at once.
`busy.py` notes what keeps the Mac busy meanwhile. The trials are:

1. as it is. Everything has to say `REAL`: it shows that an escape is seen.
2. `context`: with one public call, to learn how far that goes.
3. `all`, three times. Everything has to say the simulator's own world, and
   nothing may reach `REAL`. Datagrams, which this proxy cannot carry, and
   the app's own sockets have to be refused by name.
4. `crossed`: each with the other's world. TLS has to fail in every case.

`shop.test` has to be 127.0.0.1 in the Mac's `/etc/hosts`, which the workflow
sees to.
