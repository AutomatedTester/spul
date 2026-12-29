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

    # A job waiting. `end_work` ends its work, `told` is whether it was said to
    # be queued, and `due` when it is to run, if that is later. Until it is
    # told, `before` is the one it took the place of.
    Waiting = Struct.new(:end_work, :trace, :told, :due, :before)

    def initialize(probe)
      @probe = probe
      @lock = Mutex.new
      # [queue, id] => a Waiting, until it starts here.
      # One that starts in another process stays: the daemon, which hears of
      # both, stops counting it.
      @waiting = {}
      @running = Hash.new(0)
      # The ids of the jobs being given to a queue right now, each with the
      # threads that do so.
      @queuing = {}
      @told = ConditionVariable.new
    end

    # Around a call that gives a queue jobs and then tells of it.
    def queuing(ids, jobs)
      finish = nil
      Work.uninterrupted { finish = about_to_queue(ids, jobs) }
      yield
    ensure
      finish&.call
    end

    # Before a queue is given jobs. A worker can be handed one before the queue
    # is said to have it: one in this process waits by its id, and for one in
    # another the daemon does, as `jobs`, those that can run at once and their
    # traces, are work already. The proc this returns ends that, once the queue
    # is said to have them or has refused them.
    def about_to_queue(ids, jobs)
      by = Thread.current
      @lock.synchronize { ids.each { |id| (@queuing[id] ||= []) << by } }
      places = announce(jobs)
      lambda do
        Work.uninterrupted do
          given, places = places, nil
          announced(ids, by, given) if given
        end
        nil
      end
    end

    # The service's time, in milliseconds since 1970.
    def now = @probe.wall

    # Waits until whoever queues the job with this id has told of it, unless
    # that is the calling thread.
    def await_queued(id)
      ends = Clock.real_monotonic + PATIENCE_S
      @lock.synchronize do
        while @queuing[id]&.none?(Thread.current) && (left = ends - Clock.real_monotonic).positive?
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
      waits(job, -> { clock.forget(alarm) }, trace, due:)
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

    def waits(job, end_work, trace, told: true, due: nil)
      waiting = Waiting.new(end_work, trace, told, due)
      before = @lock.synchronize { (waiting.before = @waiting[job.key]).tap { @waiting[job.key] = waiting } }
      before&.end_work&.call
      waiting.before = nil if told
      waiting
    end

    # Whether the job is work already, as one that is being queued. Now it is.
    def announced?(job)
      @lock.synchronize do
        waiting = @waiting[job.key]
        next if waiting.nil? || waiting.told

        waiting.before = nil
        waiting.told = true
      end
    end

    # Makes work of jobs about to be queued. Returns, for each, itself and its
    # place among those that wait. One queued earlier is listed until then, as
    # this process may not know that it has run: the daemon has to see it go to
    # take it for announced anew.
    def announce(jobs)
      before = @lock.synchronize { jobs.to_h { |job, _| [job.key, @waiting[job.key]] }.compact }
      unless before.empty?
        # So that the service is not idle in between.
        rest = @probe.work.add("other", "queueing jobs")
        @probe.work.together { before.each_value { |waiting| waiting.end_work.call } }
      end
      @probe.work.together do
        jobs.map { |job, trace| [job, wait(job, trace, told: false)] }.tap { rest&.call }
      end
    end

    # After the queue has the jobs, or has refused them.
    def announced(ids, by, places)
      @probe.work.together { places.each { |place| never_queued(*place) } }
      @lock.synchronize do
        ids.each do |id|
          threads = @queuing[id]
          threads.delete_at(threads.index(by))
          @queuing.delete(id) if threads.empty?
        end
        @told.broadcast
      end
    end

    # What becomes of one that the queue did not take, or that runs here
    # already. If it was queued before, it waits as it did.
    def never_queued(job, waiting)
      return if waiting.told

      its = @lock.synchronize { @waiting.delete(job.key) if @waiting[job.key].equal?(waiting) }
      before = waiting.before
      before = before.before while before && !before.told
      if its && before
        before.due && before.due > @probe.wall ? wait_until(before.due, job, before.trace) : wait(job, before.trace)
      end
      waiting.end_work.call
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
