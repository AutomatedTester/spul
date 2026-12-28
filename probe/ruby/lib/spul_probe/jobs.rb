# frozen_string_literal: true

require_relative "trace"
require_relative "work"

module SpulProbe
  # The jobs this process has queued and runs. A job is work from when it is
  # queued until it starts, and while it runs; each step is recorded in the
  # trace the job was queued in, which it also runs in.
  class Jobs
    # Where a thread keeps the job it is running.
    RUNNING = :spul_job

    # How long a job that is to start waits, at most, to be said to be queued.
    PATIENCE_S = 1.0

    # A job running. `error` is what went wrong in it, where what runs it
    # keeps that to itself (Active Job's retry_on does).
    Run = Struct.new(:job, :error)

    # A job waiting. `end_work` ends its work, and `told` is whether it was
    # said to be queued.
    Waiting = Struct.new(:end_work, :trace, :told)

    def initialize(probe)
      @probe = probe
      @lock = Mutex.new
      # [queue, id] => a Waiting, until it starts here.
      # One that starts in another process stays: the daemon, which hears of
      # both, stops counting it.
      @waiting = {}
      @running = Hash.new(0)
      # The ids of the jobs being given to a queue right now.
      @queuing = Hash.new(0)
      @told = ConditionVariable.new
    end

    # Around a call that gives a queue jobs and then tells of it. A worker can
    # be handed one in between: one in this process waits by its id, and for
    # one in another the daemon does, as `jobs`, those that can run at once and
    # their traces, are work already.
    def queuing(ids, jobs)
      announced = {}
      begin
        @lock.synchronize { ids.each { |id| @queuing[id] += 1 } }
        Work.uninterrupted { jobs.each { |job, trace| announced[job.key] = wait(job, trace, told: false) } }
        yield
      ensure
        Work.uninterrupted { announced.each { |key, waiting| never_queued(key, waiting) } }
        @lock.synchronize do
          ids.each { |id| @queuing.delete(id) if (@queuing[id] -= 1) < 1 }
          @told.broadcast
        end
      end
    end

    # The service's time, in milliseconds since 1970.
    def now = @probe.wall

    # Waits until whoever queues the job with this id has told of it.
    def await_queued(id)
      ends = Clock.real_monotonic + PATIENCE_S
      @lock.synchronize do
        while @queuing.key?(id) && (left = ends - Clock.real_monotonic).positive?
          @told.wait(@lock, left)
        end
      end
    end

    # Queued to run now, or not before `at`, in milliseconds since 1970. It
    # is no work until then.
    def queued(job, at: nil) = Work.uninterrupted { note_queued(job, at) }

    # Taken off its queue before it started.
    def cancelled(job)
      Work.uninterrupted do
        waiting = @lock.synchronize { @waiting.delete(job.key) }
        record(job, "cancelled", Trace.current || waiting&.trace)
        waiting&.end_work&.call
      end
    end

    # Notes what went wrong in the job with this id, if it is the one the
    # calling thread runs.
    def went_wrong(id, error)
      run = Thread.current[RUNNING]
      run.error = error if run&.job&.id == id
    end

    # Runs the job in the trace it was queued in: `trace`, where the queue
    # carried it, or the one kept here.
    def run(job, trace: nil)
      run = Run.new(job)
      finish = nil
      Work.uninterrupted { finish, trace = started(job, trace) }
      Trace.in(trace) { Work.holding(RUNNING, run) { yield } }
    rescue Exception => e
      # None yet, if this came before it was made.
      run&.error = e
      raise
    ensure
      Work.uninterrupted { ended(job, run.error, trace, finish) } if finish
    end

    private

    def note_queued(job, at)
      trace = Trace.current
      # Less than a millisecond away is now: what the queue was given as the
      # time now comes back rounded up.
      later = at && at - @probe.wall >= 1
      if later
        wait_until(at, job, trace)
      elsif again?(job) || !@lock.synchronize { @running.key?(job.key) }
        wait(job, trace) unless announced?(job)
      end
      record(job, "queued", trace, **(later ? { due_ms: at } : {}))
    end

    # The daemon takes the job for waiting from then on, where workers may
    # run it. This process says so too, since it may be the one that does.
    def wait_until(due, job, trace)
      # On real time nothing tells this process that it is due.
      clock = @probe.clock or return
      alarm = clock.at(due) { wait(job, trace) }
      waits(job, -> { clock.forget(alarm) }, trace)
    end

    # Returns what ends the job's work, and the trace it runs in.
    def started(job, trace)
      waiting = @lock.synchronize do
        @running[job.key] += 1
        @waiting.delete(job.key)
      end
      trace ||= waiting ? waiting.trace : Trace.current
      # It is work before it stops waiting, so the service is never idle in
      # between.
      finish = add(job, trace)
      waiting&.end_work&.call
      record(job, "started", trace)
      [finish, trace]
    end

    def ended(job, error, trace, finish)
      if error
        record(job, "failed", trace, error: error.message.to_s.empty? ? error.class.name : error.message.to_s)
      else
        record(job, "finished", trace)
      end
    ensure
      @lock.synchronize { @running.delete(job.key) if (@running[job.key] -= 1) < 1 }
      finish.call
    end

    # Waiting to run. A worker may have claimed a job before the application
    # says that it is queued: then it does not wait. But one that its own run
    # queues is to run again.
    def again?(job) = Thread.current[RUNNING]&.job&.key == job.key

    def wait(job, trace, told: true)
      waits(job, add(job, trace, queued: true), trace, told:)
    end

    def waits(job, end_work, trace, told: true)
      waiting = Waiting.new(end_work, trace, told)
      before = @lock.synchronize { @waiting[job.key].tap { @waiting[job.key] = waiting } }
      before&.end_work&.call
      waiting
    end

    # Whether the job is work already, as one that is being queued. Now it is.
    def announced?(job)
      @lock.synchronize do
        waiting = @waiting[job.key]
        waiting.told = true if waiting && !waiting.told
      end
    end

    # The queue did not take it, or it runs here already.
    def never_queued(key, waiting)
      @lock.synchronize { @waiting.delete(key) if !waiting.told && @waiting[key].equal?(waiting) }
      waiting.end_work.call unless waiting.told
    end

    def add(job, trace, **rest)
      @probe.work.add("job", job.key.join(" "), detail: job.kind, trace_id: trace&.trace_id, **rest)
    end

    def record(job, phase, trace, **rest)
      @probe.record({ kind: "job", phase:, queue: job.queue, job: job.kind, id: job.id, **rest }, trace)
    end
  end

  # One job, as the application names it.
  class Job
    attr_reader :queue, :kind, :id

    def initialize(queue, kind, id)
      @queue, @kind, @id = [queue, kind, id].map(&:to_s)
      raise ArgumentError, "a job needs a queue, a kind and an id" if [@queue, @kind, @id].any?(&:empty?)
    end

    def key = [queue, id]

    # Call this once it is queued: to run now, or not before the Time `at`.
    def queued(at: nil)
      jobs&.queued(self, at: at && Job.due(at))
      self
    end

    # Call this once it is taken off its queue before it has started.
    def cancelled
      jobs&.cancelled(self)
      self
    end

    # The first whole millisecond in which a queue finds a job due at `time`.
    # It compares microseconds, which is as much as a database keeps.
    def self.due(time)
      # A DateTime has no to_r.
      time = time.to_time if time.respond_to?(:to_time)
      (time.to_r.round(6) * 1000).ceil
    end

    # Runs the job, which is what the block does.
    def run(&)
      found = jobs
      found ? found.run(self, &) : yield
    end

    private

    def jobs = (probe = Service.current)&.connected? ? probe.jobs : nil
  end
end
