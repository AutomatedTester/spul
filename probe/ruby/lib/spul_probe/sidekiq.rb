# frozen_string_literal: true

require_relative "active_job"
require_relative "constants"
require_relative "jobs"
require_relative "pollers"
require_relative "trace"
require_relative "wrapping"

module SpulProbe
  # The jobs an application gives to Sidekiq itself, and those Active Job
  # gives to it. Each is one item of JSON in Redis, which carries the trace it
  # was queued in along, so it runs in that trace in another process too.
  #
  # Sidekiq asks the application's clock when a job is due, so one for later,
  # or a failed one that is tried again, waits for the virtual clock. What it
  # waits for in between, it waits for on real time (see callers.rb).
  module Sidekiq
    TRACE = "spul_traceparent"

    # What Active Job's jobs are to Sidekiq, now and before Sidekiq 7.3.
    WRAPPERS = %w[Sidekiq::ActiveJob::Wrapper ActiveJob::QueueAdapters::SidekiqAdapter::JobWrapper].freeze
    # The sets a job waits in. In the third, "dead", it no longer does.
    WAITING = %w[schedule retry].freeze

    # Where a thread keeps that it moves jobs that are due to their queues.
    MOVING = :spul_sidekiq_moving
    # Where it keeps the retries of the job it runs, to be told once that has ended.
    RETRIES = :spul_sidekiq_retries

    class << self
      # The probe, when there is a daemon to tell.
      def probe
        found = Service.current
        found if found&.connected?
      end

      # Whether it is this that tells of the jobs Active Job gives to Sidekiq.
      def tells?(adapter)
        adapter == "sidekiq" && defined?(::Sidekiq::Client) && ::Sidekiq::Client.private_method_defined?(:raw_push)
      end

      def wrapped?(payload) = WRAPPERS.include?(payload["class"].to_s) && payload["args"]&.first.is_a?(Hash)

      # The job that Sidekiq keeps as this. One of Active Job's goes by the id
      # it has there, as it does when it runs.
      def job(payload, queue = payload["queue"])
        if wrapped?(payload)
          data = payload["args"].first
          Job.new(data["queue_name"] || "default", data["job_class"], data["job_id"])
        else
          Job.new(queue || "default", payload["class"], payload["jid"])
        end
      end

      def trace(payload)
        Trace.parse(wrapped?(payload) ? payload["args"].first[ActiveJob::TRACE] : payload[TRACE])
      end

      # Notes that a job is on its queue, or is to be at `at`, in seconds since 1970.
      def queued(payload, at = nil)
        to = probe&.jobs or return
        found = job(payload)
        Trace.in(trace(payload) || Trace.current) { to.queued(found, at: at && Job.due(at)) }
      end

      # Gives jobs to Sidekiq, which is what the block does.
      def pushing(jobs, payloads)
        now = Trace.current
        payloads.each { |payload| payload[TRACE] = now.header if now && !wrapped?(payload) }
        # Read first, as Sidekiq may take the time out of what it is given.
        times = payloads.map { |payload| payload["at"] }
        jobs.queuing(payloads.map { |payload| payload["jid"] }) do
          yield.tap { payloads.zip(times) { |payload, at| queued(payload, at) } }
        end
      end

      # Notes that jobs were taken off, given as Sidekiq keeps them. One that
      # is not JSON never was a job.
      def cancelled(texts)
        to = probe&.jobs or return
        texts.each do |text|
          payload = read(text) or next
          Trace.in(Trace.current || trace(payload)) { to.cancelled(job(payload)) }
        end
      end

      def read(text)
        payload = ::Sidekiq.load_json(text)
        payload if payload.is_a?(Hash) && payload["class"] && payload["jid"]
      rescue JSON::ParserError
        nil
      end

      # Something of Sidekiq's that the probe reads in Redis. If it fails, what
      # it was read for must not.
      def look
        yield
      rescue StandardError => e
        warn("spul: the service probe could not follow a Sidekiq job: #{e.message}")
        nil
      end

      # Runs a job, or whatever a worker makes of it, which is what the block does.
      def run(jobs, payload, queue)
        jobs.await_queued(payload["jid"])
        retries = []
        Work.holding(RETRIES, retries) do
          # Active Job tells of its own.
          wrapped?(payload) ? yield : follow(jobs, payload, queue) { yield }
        end
      ensure
        retries&.each { |retried, at| queued(retried, at) }
      end

      private

      # A job that stops to go on later has not failed, though Sidekiq raises
      # an error to say so.
      def follow(jobs, payload, queue)
        gave_way = nil
        result = jobs.run(job(payload, queue), trace: trace(payload)) do
          yield
        rescue ::Sidekiq::JobRetry::Skip => e
          gave_way = e
          nil
        end
        raise gave_way if gave_way

        result
      end
    end

    module Client
      # One that the application's middleware stops as it comes due is lost.
      def push(item)
        super.tap do |id|
          Sidekiq.cancelled([::Sidekiq.dump_json(item)]) if id.nil? && Thread.current[MOVING]
        end
      end

      private

      def raw_push(payloads)
        jobs = Sidekiq.probe&.jobs
        # One that has come due was told of when it was queued. Sidekiq's
        # testing modes have no queue.
        return super if !jobs || Thread.current[MOVING] || (defined?(::Sidekiq::Testing) && ::Sidekiq::Testing.enabled?)

        Sidekiq.pushing(jobs, payloads) { super }
      end
    end

    # What moves jobs that are due to their queues.
    module Enq
      def enqueue_jobs(...) = Work.holding(MOVING, true) { super }
    end

    # A worker's thread.
    module Processor
      private

      def process(work)
        jobs = Sidekiq.probe&.jobs
        payload = jobs && Sidekiq.read(work.job)
        payload ? Sidekiq.run(jobs, payload, work.queue_name) { super } : super
      end
    end

    module JobRetry
      # A worker that has to stop before its job has ended says no more of it.
      def global(text, ...)
        super
      rescue ::Sidekiq::Shutdown => e
        payload = Sidekiq.read(text)
        Sidekiq.probe&.jobs&.went_wrong(Sidekiq.job(payload).id, e) if payload
        raise
      end

      private

      # Whether the job is tried again, and when, Sidekiq tells nobody. But it
      # leaves `payload` as it put it in the set.
      def process_retry(_instance, payload, *)
        super.tap do
          at = Sidekiq.probe && Sidekiq.look { redis { |redis| redis.zscore("retry", ::Sidekiq.dump_json(payload)) } }
          (Thread.current[RETRIES] || []) << [payload, at.to_f] if at
        end
      end
    end

    # Looks which jobs are due as soon as the clock has moved, and then often
    # for a while (see pollers.rb).
    module Poller
      def start
        Pollers.add(self)
        super
      end

      def terminate
        Pollers.remove(self)
        super
      end

      def wake_up = @sleeper << 0

      private

      # Some may be due by now. Without a virtual clock, Sidekiq waits first.
      def initial_wait
        wake_up
        super
      end

      def random_poll_interval = Pollers.nap(super)

      # What it draws at its own pace is not to change what the jobs draw.
      def rand(...) = (@spul_random ||= Random.new(0)).rand(...)
    end

    # Which queue it looks in first, where some have more weight, it draws
    # each time it looks.
    module Fetch
      def initialize(...)
        super
        random = Random.new(0)
        @queues&.define_singleton_method(:shuffle) { super(random:) }
      end
    end

    # What takes jobs off, from sidekiq/api and so from Sidekiq's pages.
    module Queue
      def clear
        jobs = Sidekiq.probe && Sidekiq.look { ::Sidekiq.redis { |redis| redis.lrange("queue:#{name}", 0, -1) } }
        super.tap { Sidekiq.cancelled(jobs) if jobs }
      end
    end

    module JobRecord
      # Of a job in a set, SortedEntry has its own.
      def delete = super.tap { |gone| Sidekiq.cancelled([value]) if gone }
    end

    module SortedEntry
      # Where it waited, it does no more. It waits anew.
      def reschedule(at)
        super.tap do
          if WAITING.include?(parent.name)
            Sidekiq.cancelled([value])
            Sidekiq.queued(item, at.to_f)
          end
        end
      end

      private

      # To run it now, or never.
      def remove_job
        super do |text|
          Sidekiq.cancelled([text]) if WAITING.include?(parent.name)
          yield text
        end
      end
    end

    module SortedSet
      def clear
        jobs = Sidekiq.probe && WAITING.include?(name) && Sidekiq.look { ::Sidekiq.redis { |redis| redis.zrange(name, 0, -1) } }
        super.tap { Sidekiq.cancelled(jobs) if jobs }
      end
    end

    module JobSet
      def schedule(timestamp, job)
        super.tap { Sidekiq.queued(job, timestamp.to_f) if WAITING.include?(name) }
      end

      def pop_each
        super do |text, score|
          Sidekiq.cancelled([text]) if WAITING.include?(name)
          yield text, score
        end
      end

      def delete_by_value(name, value)
        super.tap { |gone| Sidekiq.cancelled([value]) if WAITING.include?(name) && gone?(gone) }
      end

      def delete_by_jid(score, id)
        entry = fetch(score, id).first if Sidekiq.probe && WAITING.include?(name)
        super.tap { |gone| Sidekiq.cancelled([entry.value]) if entry && gone?(gone) }
      end

      # Its other name.
      def delete(...) = delete_by_jid(...)

      private

      # How many Redis removed, or whether it did.
      def gone?(answer) = answer == true || (answer.is_a?(Integer) && answer.positive?)
    end

    # Sidekiq takes a time before September 2001, less than this many seconds
    # after 1970, for how long to wait. The virtual clock starts in 2000.
    LONG_AGO = 1_000_000_000

    # What to give Sidekiq for `time`, a time or how long to wait: how long,
    # where it would mistake it. No job is to wait for half as long as it is
    # since 1970.
    def self.wait(time)
      now = Time.now.to_f
      seconds = time.to_f
      now < LONG_AGO && seconds > now / 2 && seconds < LONG_AGO ? seconds - now : time
    end

    # Sidekiq makes one of these from the other by an alias, in a module: what
    # goes before that module would be in the alias too. So each job's class
    # gets these after Sidekiq's.
    module Included
      def included(job) = super.tap { job.extend(ClassMethods) }
    end

    module ClassMethods
      def perform_in(time, ...) = super(Sidekiq.wait(time), ...)
      def perform_at(time, ...) = super(Sidekiq.wait(time), ...)
    end

    module Setter
      private

      def at(time) = super(Sidekiq.wait(time))
    end

    module ToQueue
      def enqueue_to_in(queue, time, ...) = super(queue, Sidekiq.wait(time), ...)
    end

    # What Sidekiq has, and what goes before it. Under a virtual clock there is more.
    ALWAYS = {
      "Client" => Client, "Processor" => Processor, "JobRetry" => JobRetry, "Scheduled::Enq" => Enq, "Queue" => Queue,
      "JobRecord" => JobRecord, "SortedEntry" => SortedEntry, "SortedSet" => SortedSet, "JobSet" => JobSet
    }.freeze
    ON_A_CLOCK = { "BasicFetch" => Fetch, "Scheduled::Poller" => Poller, "Job::Setter" => Setter }.freeze

    def self.install(clock)
      (clock ? ALWAYS.merge(ON_A_CLOCK) : ALWAYS).each do |name, ours|
        Constants.on("Sidekiq::#{name}") { |theirs| Wrapping.wrap(theirs, ours) }
      end
      return unless clock

      Constants.on("Sidekiq::Client") { |client| Wrapping.wrap(client.singleton_class, ToQueue) }
      Constants.on("Sidekiq::Job") { |job| Wrapping.wrap(job.singleton_class, Included) }
    end
  end
end
