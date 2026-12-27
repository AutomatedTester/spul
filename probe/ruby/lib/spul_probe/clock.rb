# frozen_string_literal: true

module SpulProbe
  # The service's virtual clock: it moves only when the daemon sends
  # clock.advance. See spec/probe.md, "Service probes".
  #
  # A Ruby service sets a timer by sleeping. A `sleep` waits here until
  # `advance` reaches its end. `advance` wakes the sleepers due, in due
  # order (ties in the order they began), with the clock at each one's due
  # time, and lets each go as far as it can before the next, so a loop that
  # sleeps a second at a time turns once for every second.
  #
  # Reading the clock takes no lock, since a signal handler may do it.
  class Clock
    # The runtime's own, before the probe replaces them.
    REAL_SLEEP = Kernel.instance_method(:sleep)
    REAL_CLOCK = Process.method(:clock_gettime).unbind

    # How long a woken thread has to be waiting for something else (a
    # query, a lock) before the clock goes on without it.
    BLOCKED_S = 0.01
    # How long a woken thread may keep running before that is an error.
    RUNNING_S = 10.0

    # Something to do once the clock gets there. It waits among the sleepers,
    # but is no timer of the service's: whoever set it tells the daemon.
    Alarm = Struct.new(:due, :order, :ring) do
      def thread = nil
    end

    class Sleeper
      attr_reader :due, :order, :thread, :wake
      attr_accessor :state, :roused

      def initialize(due, order)
        @due = due
        @order = order
        @thread = Thread.current
        @wake = ConditionVariable.new
        @state = :asleep # then :due, once the clock is there, then :awake
        @roused = false
      end

      def waiting? = state == :asleep && !roused

    end

    def self.real_monotonic = REAL_CLOCK.bind_call(Process, Process::CLOCK_MONOTONIC)

    # The shortest sleep, in milliseconds: about what the system's takes. A
    # shorter one could be too small to move the clock at all.
    SHORTEST_MS = 0.05

    # `changed` is called when what is waiting, or due next, has changed.
    def initialize(now_ms, blocked_s: BLOCKED_S, &changed)
      @start = now_ms
      @now = now_ms
      @changed = changed || -> {}
      @released_at = nil
      @order = 0
      @blocked_s = blocked_s
      after_fork
    end

    # The clock's position in milliseconds since 1970. Once released, it
    # runs on from where it was at the runtime's own pace.
    def now
      released_at = @released_at
      released_at ? @now + ((Clock.real_monotonic - released_at) * 1000.0) : @now
    end

    # Milliseconds since the clock started.
    def elapsed = now - @start

    def released? = !@released_at.nil?

    # When the earliest sleeper is due, or nil.
    def next_due
      @lock.synchronize { earliest(timers)&.due }
    end

    # ProbeClockState.
    def state(fired = 0)
      @lock.synchronize do
        { now_ms: now, fired:, pending: timers.size, next_due_ms: earliest(timers)&.due }
      end
    end

    # Waits until the clock has moved on by `seconds`, a positive number.
    # `rouse` ends it early.
    def sleep(seconds)
      sleeper = nil
      begin
        @lock.synchronize do
          begin_sleep(sleeper = Sleeper.new(@now + [seconds * 1000.0, SHORTEST_MS].max, @order += 1)) unless released?
        end
        return real_sleep(seconds) unless sleeper

        @changed.call
        # A signal handled on this thread ends the wait too, but not the sleep.
        @lock.synchronize { sleeper.wake.wait(@lock) while sleeper.waiting? && !released? }
      ensure
        early = sleeper && @lock.synchronize { woken(sleeper) }
        @changed.call if early
      end
      return unless early && released? && !sleeper.roused

      # Released while it slept: the rest is on real time.
      left = sleeper.due - now
      real_sleep(left / 1000.0) if left.positive?
    end

    # Ends a thread's sleep early, as Thread#wakeup does.
    def rouse(thread)
      @lock.synchronize do
        sleeper = @sleepers.find { |s| s.thread.equal?(thread) } or return
        sleeper.roused = true
        sleeper.wake.signal
      end
    rescue ThreadError
      # A signal handler may not take the lock, but another thread may.
      Thread.new { rouse(thread) }
    end

    # Runs the block when the clock gets to `due`, on the thread that moves
    # it. Released, the clock runs it no more. Returns what `forget` takes.
    def at(due, &ring)
      @lock.synchronize { Alarm.new(due, @order += 1, ring).tap { |alarm| @sleepers << alarm } }
    end

    def forget(alarm)
      @lock.synchronize { @sleepers.delete_if { |sleeper| sleeper.equal?(alarm) } }
    end

    # Moves the clock to `to`, waking every sleeper due by then.
    def advance(to)
      raise ArgumentError, "clock.advance needs a finite to_ms" unless to.is_a?(Numeric) && to.to_f.finite?

      fired = 0
      @lock.synchronize { check(to) }
      while (sleeper = @lock.synchronize { wake_next(to) })
        if sleeper.is_a?(Alarm)
          sleeper.ring.call
        else
          fired += 1
          @changed.call
          @lock.synchronize { let_run(sleeper) }
        end
      end
      @lock.synchronize { @now = to unless released? }
      @changed.call
      state(fired)
    end

    # Notes that the calling thread has got on with something, such as a
    # query answered: it is not stuck, however often it is seen waiting.
    def progress
      @progress += 1 if @running.equal?(Thread.current)
    end

    # Hands the clock to real time, for when the daemon has gone: it runs on
    # from its position, and what sleeps sleeps the rest for real.
    def release
      @lock.synchronize do
        return if released?

        @released_at = Clock.real_monotonic
        @sleepers.reject! { |sleeper| sleeper.is_a?(Alarm) }
        @sleepers.each { |sleeper| sleeper.wake.signal }
      end
      @changed.call
    end

    # In a forked child the other threads are gone, asleep or not.
    def after_fork
      @lock = Mutex.new
      @turned = ConditionVariable.new
      @sleepers = []
      @running = nil
      @progress = 0
    end

    # Moves a forked child's clock on to where the daemon says it is now.
    def catch_up(now_ms)
      @lock.synchronize { @now = now_ms if !released? && now_ms > @now }
    end

    private

    def timers = @sleepers.reject { |sleeper| sleeper.is_a?(Alarm) }

    def earliest(sleepers) = sleepers.min_by { |sleeper| [sleeper.due, sleeper.order] }

    def begin_sleep(sleeper)
      @sleepers << sleeper
      # A thread that was woken and sleeps again has had its turn.
      if @running.equal?(Thread.current)
        @running = nil
        @turned.signal
      end
    end

    def check(to)
      raise "the clock was released to real time" if released?
      raise ArgumentError, "clock.advance to #{to} is before the clock's position, #{@now}" if to < @now
    end

    def wake_next(to)
      return if released?

      sleeper = earliest(@sleepers)
      return unless sleeper && sleeper.due <= to

      @sleepers.delete(sleeper)
      @now = sleeper.due if sleeper.due > @now
      return sleeper if sleeper.is_a?(Alarm)

      sleeper.state = :due
      @running = sleeper.thread
      @progress = 0
      sleeper.wake.signal
      sleeper
    end

    # Whether the sleeper woke before the clock got there: it was roused,
    # stopped by an exception, or the clock was released.
    def woken(sleeper)
      sleeper.state = :awake
      @turned.signal
      !@sleepers.delete(sleeper).nil?
    end

    # Waits, with the lock, until the thread just woken sleeps again, ends,
    # or waits for something that is not the clock.
    def let_run(sleeper)
      thread = sleeper.thread
      began = blocked_since = Clock.real_monotonic
      progress = @progress
      while @running.equal?(thread) && thread.alive?
        now = Clock.real_monotonic
        if sleeper.state != :awake || thread.status != "sleep" || progress != @progress
          blocked_since = now
          progress = @progress
        end
        break if now - blocked_since >= @blocked_s
        raise "a thread woken at #{sleeper.due} was still running after #{RUNNING_S} s" if now - began > RUNNING_S

        @turned.wait(@lock, 0.001)
      end
    ensure
      @running = nil
    end

    def real_sleep(seconds)
      REAL_SLEEP.bind_call(self, seconds)
      nil
    end
  end
end
