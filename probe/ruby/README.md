# The Ruby service probe

Spul loads this probe into each Ruby service it starts with a probe
(`runtime = "ruby"` in `[services]`, see `spec/services.md`), by putting
`lib/` first on the service's `RUBYLIB` and `-rspul_probe` in its `RUBYOPT`,
so `bundle exec` and binstubs load it too. It needs Ruby 3.3 or later and no
change to the application. What it does is fixed by `spec/probe.md`, "Service
probes".

It uses core Ruby and its socket library only, and none of the libraries
Ruby ships as default gems (`json`, `date`, `uri`, `timeout`, `securerandom`).
Requiring one activates the version Ruby came with, and Bundler then refuses
a `Gemfile.lock` that names another.

- **Connecting.** With `SPUL_PROBE_URL`, `SPUL_PROBE_TOKEN` and
  `SPUL_SERVICE` set, it opens a WebSocket to the daemon, says `hello` and
  waits for `welcome` before the application runs. Without them, or if the
  daemon cannot be reached or refuses it, the service runs unchanged. A
  process forked after it connected (a Puma worker, say) connects on its own.
- **Work.** Each request Puma is serving, each `Net::HTTP` call not yet
  answered, each query while it runs and each connection to Postgres while
  it opens, each job on a queue and each that runs, and each piece of
  declared work, sent as `work` whenever it changes.
- **Records.** Each request, when received and when answered. A stream of
  events (`text/event-stream`) is answered, and no longer work, once it
  begins. A connection the application takes over (Rack's `hijack`, as Action
  Cable does) is work only until it has. Each query pg runs, once answered,
  with its statement, database, rows and duration; Active Record's own, about
  the types and tables there are, are left out, since how often it asks
  depends on how many connections its pool happened to open.
- **The trace.** A request's `traceparent` is kept while it is served, for the
  threads and fibers it starts and what it gives a Concurrent Ruby thread pool
  too, and added to every `Net::HTTP` call made
  meanwhile that has none of its own. Most Ruby clients use `Net::HTTP`
  (Faraday, HTTParty, `open-uri`, and Stripe's and AWS's libraries).
- **Requests to other machines.** They go through the proxy Spul names in
  `HTTPS_PROXY` and `HTTP_PROXY`, also from `Net::HTTP` when it is given
  another proxy or told to use none, and from the `http` gem, which reads no
  such variable. A client with certificates of its own, as Stripe's library
  has, trusts the proxy's too, for connections to the proxy only (all that share
  one `OpenSSL::X509::Store` trust it from the first of those on). Any other
  TCP connection from Ruby code to another machine, such as mail by SMTP, fails as
  one that nobody answers (`Errno::ECONNREFUSED`), and is reported as
  `blocked`, by the name the service looked up where there was one. This
  machine is open: loopback, its own addresses, and a name
  that has only those. In an open world (`SPUL_OUTSIDE=open`), or where Spul
  names no proxy, none of this happens.
- **The clock.** Under a virtual clock: `Time.now`, `Time.new` without
  arguments, `Date.today`, `DateTime.now`, `Process.clock_gettime` for the
  real and monotonic clocks, and `sleep`. A sleep ends when the clock gets
  there. `clock.advance` wakes one sleeper at a time, with the clock at that
  sleeper's time, and waits until its thread sleeps again, ends, or has
  waited 10 ms for something else, so a loop that sleeps a second at a time
  turns once for every second. A timer is over once its thread is awake: what
  the thread then waits for is work if it is one of the kinds above. If the daemon goes away, the clock is handed
  to real time.
- **What keeps real time.** Waits with a deadline (`Timeout.timeout`,
  `Queue#pop`, `ConditionVariable#wait`, `Thread#join`, `IO.select`), so they
  still end. So does the monotonic clock, and `sleep`, for the code of Ruby's
  own library and of the servers, connection pools and job runners listed in
  `lib/spul_probe/callers.rb` (Puma, Active Record, `concurrent-ruby` and
  others): they measure those waits with it, and nap in the background.
  `Time.now` is virtual for them too. EventMachine, and a
  `Concurrent::ScheduledTask` or `TimerTask` the application sets, are
  reported as `escaped`, and so is a `Ractor`, whose code reads the runtime's
  own time and random numbers.
- **Random numbers.** `Kernel#rand`, `Random`, what shuffles and samples,
  `SecureRandom` and `OpenSSL::Random`, seeded from the world's seed, the
  service, the program the process runs and which fork of its parent it is. So they repeat
  from run to run, and a web server and its job runner do not make the same
  ids. With several threads drawing at once, which gets which number still
  depends on the threads.

An application declares work the probe cannot see with `declare`. The
constant is there only under Spul:

```ruby
finished = SpulProbe.declare("price-refresh") if defined?(SpulProbe)
# ...
finished&.call
```

With a block, the work lasts as long as the block.

It reports the jobs it queues and runs with `job(queue, kind, id)`: a job is
work from when it is queued until it starts, and while it runs, and is
recorded queued, started, and finished or failed, in the trace it was queued
in when the same process runs it:

```ruby
SpulProbe.job("mail", "send-receipt", order.id).queued # once it is queued
SpulProbe.job("mail", "send-receipt", id).run { deliver(id) }
```

`queued(at: time)` is for one that is not to run before then, and `cancelled`
for one taken off the queue before it started.

Active Job's jobs need none of this. Each is recorded, whichever queue it is
on, once the queue has it, and when it starts and ends. On a queue that is a
table (Solid Queue, GoodJob, Delayed Job, Que) that is once the transaction
it was queued in is committed. So are the jobs Solid Queue queues itself: its
recurring tasks, and what a batch ends with. It carries its trace along with its arguments, so
it runs in that trace in another process too. A job queued for later is work
once the clock gets to its time, which its record gives. One taken off Solid
Queue before it starts (`discard` or `destroy`), or that Solid Queue drops as
a duplicate, is recorded as cancelled. One that `retry_on` or `discard_on` handled,
or that goes on later from the step that failed, is recorded as failed, with
its error. What Solid Queue and other queues
look up for themselves, over and over on real time, is not recorded.

Jobs of a class that includes `Sidekiq::Job` need nothing either, with Sidekiq
7 or 8. Each is recorded once Redis has it, and when it starts and ends, and
carries its trace along as `spul_traceparent`, beside its arguments. One queued
with `perform_in` or `perform_at`, and one that failed and is tried again, is
work once the clock gets to its time, which its record gives. One that failed
for good is not queued again. One that is deleted, killed or cleared from its
queue, the schedule or the retries, with `sidekiq/api` or on Sidekiq's pages,
is recorded as cancelled, and so is one that the application's middleware
stops once it is due. One that is moved to another time, or run at once, is
cancelled and queued anew. A job that Active Job gives to Sidekiq is recorded
once, by Active Job's id for it, and so is each time Sidekiq tries it again.
Two things differ under Spul. Sidekiq looks for jobs that are due as soon as
the clock has moved, instead of every few seconds. And it takes a number below
1,000,000,000, which is September 2001, for how long to wait, while the clock
starts in 2000: the probe has it take a time for a time.

Its tests run on Sidekiq 8.1; 8.0, 7.3 and 7.0 were tried by hand. They need
Redis, which has no build for Windows, so there Sidekiq has not been tried.
Neither have Sidekiq Pro and Enterprise. What a service asks of Redis for
itself is not recorded.

Once the clock has moved, Solid Queue's dispatcher and workers look for jobs
at once, and then every 50 ms for five seconds of real time, whatever their
`polling_interval`. So a job that has come due starts as soon as a worker has
room for it. Two things to know: its recurring tasks run on real time, and a
worker says it is alive once a real minute, so for up to a minute after a jump
of more than five minutes its supervisor could take it for dead, if the
supervisor happens to check (every five real minutes) just then.

What a service asks SQLite through the `sqlite3` gem (2.12 is tested), by itself or
under Active Record, is recorded too, also by jobs on Solid Queue in SQLite:

- A statement is recorded once it has given its last row, is reset or closed, or once
  another is asked after `step` or `next` took rows of it. `execute_batch` is one
  record, and a `PRAGMA` is none. A statement that is left as it is, and never
  finished or closed, is not recorded.
- It runs on the thread that asks for it, so it is no work.
- Under a virtual clock, `CURRENT_TIMESTAMP`, `datetime('now')`, `unixepoch()` and
  SQLite's other functions for the time give the session's time, in a column's
  default, a trigger and a view too. SQLite refuses `date('now')`
  in an index, but not under this clock. SQLite's wait for a lock (`timeout` in `database.yml`) keeps real time.

Not yet: a job that failed for good and is put back on Solid Queue by hand
(`retry`), jobs that queues other than Sidekiq run without Active Job, pg's
`send_query`, `copy_data` and pipelines, servers other than Puma, and the work
and the trace of clients that do not use `Net::HTTP` (`http`, HTTPX, Excon,
Typhoeus). A connection that a C library makes itself, as pg, curl and gRPC
do, is not refused, and one of theirs with certificates of its own does not
trust the proxy.

Its tests need the gems in the `Gemfile`; the probe itself needs none:

```sh
bundle install
bundle exec rake test
```

`spul test run --selection all --filter rb:ruby` runs them too. The checks that
every service probe passes are in `probe/conformance`, and need the same gems.
