# frozen_string_literal: true

require_relative "constants"
require_relative "jobs"
require_relative "trace"

module SpulProbe
  # The jobs Active Job queues and runs, whichever queue it uses: a job
  # carries the trace it was queued in along with its arguments, so it runs in
  # that trace in another process too.
  module ActiveJob
    TRACE = "spul_traceparent"

    # Where a thread keeps the jobs the application is handing to their queue.
    ENQUEUING = :spul_enqueuing
    # The queues that are tables: a job is on one once its transaction has
    # been committed, and never was if that is rolled back.
    TABLES = %w[delayed_job good_job que solid_queue].freeze

    class << self
      # Hands these jobs to their queue, which is what the block does.
      def enqueuing(jobs)
        thread = Thread.current
        before = thread[ENQUEUING]
        thread[ENQUEUING] = jobs
        result = yield
        jobs.each { |job| queued(job, table: TABLES.include?(job.class.queue_adapter_name.to_s)) }
        result
      ensure
        thread[ENQUEUING] = before
      end

      def queued(job, table:)
        return unless job.successfully_enqueued? && job.enqueue_error.nil?

        # Read now: a job queued again has these set back to what they were.
        found = Job.new(job.queue_name || "default", job.class.name || "job", job.job_id)
        at = job.scheduled_at && due(job.scheduled_at)
        after_commit(table) { Service.current&.jobs&.queued(found, at:) }
      end

      private

      # The first whole millisecond in which a queue finds a job due then. It
      # compares microseconds, which is as much as a database keeps.
      def due(time) = (time.to_r.round(6) * 1000).ceil

      def after_commit(table, &)
        if table && defined?(::ActiveRecord) && ::ActiveRecord.respond_to?(:after_all_transactions_commit)
          ::ActiveRecord.after_all_transactions_commit(&)
        else
          yield
        end
      end
    end

    module Core
      def serialize
        trace = Trace.current
        trace ? super.merge(TRACE => trace.header) : super
      end
    end

    # What hands a job to its queue, once any transaction it waits for has
    # been committed.
    module Enqueuing
      private

      def raw_enqueue
        ActiveJob.enqueuing([self]) { super }
      end
    end

    module PerformAllLater
      def perform_all_later(*jobs)
        jobs = jobs.flatten
        ActiveJob.enqueuing(jobs) { super(jobs) }
      end
    end

    # What Solid Queue queues by itself, a recurring task or what a batch ends
    # with, comes to it without Active Job.
    module SolidQueue
      def enqueue(job, ...)
        return super if Thread.current[ENQUEUING]&.any? { |handed| handed.equal?(job) }

        super.tap { ActiveJob.queued(job, table: true) }
      end
    end

    # Runs what a queue has handed back.
    module Execute
      def execute(data)
        probe = Service.current
        return super unless probe&.connected?

        job = Job.new(data["queue_name"] || "default", data["job_class"], data["job_id"])
        probe.jobs.run(job, trace: Trace.parse(data[TRACE])) { super }
      end
    end

    # What goes wrong in a job, before retry_on or discard_on deals with it.
    module Execution
      def rescue_with_handler(exception, ...)
        Service.current&.jobs&.went_wrong(job_id, exception)
        super
      end
    end

    # A job of several steps goes on later from the one that failed. One that
    # stops because its worker does has not failed.
    module Continuable
      private

      def resume_job(exception)
        Service.current&.jobs&.went_wrong(job_id, exception) if exception.is_a?(StandardError)
        super
      end
    end

    def self.install
      Constants.on("ActiveJob") { |jobs| jobs.singleton_class.prepend(PerformAllLater) }
      Constants.on("ActiveJob::Core") { |core| core.prepend(Core) }
      Constants.on("ActiveJob::Enqueuing") { |enqueuing| enqueuing.prepend(Enqueuing) }
      Constants.on("ActiveJob::Continuable") { |continuable| continuable.prepend(Continuable) }
      Constants.on("SolidQueue::Job") { |jobs| jobs.singleton_class.prepend(SolidQueue) }
      Constants.on("ActiveJob::Execution") { |execution| execution.prepend(Execution) }
      Constants.on("ActiveJob::Execution::ClassMethods") { |methods| methods.prepend(Execute) }
    end
  end
end
