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
    # Where a thread keeps what is to end with the transaction it is in.
    ENDING = :spul_ending
    # The queues that are tables: a job is on one once its transaction has
    # been committed, and never was if that is rolled back.
    TABLES = %w[delayed_job good_job que solid_queue].freeze

    class << self
      # Hands these jobs to their queue, which is what the block does.
      def enqueuing(jobs)
        # What tells of one by itself takes it out.
        handed = jobs.dup
        in_tables, others = jobs.reject { |job| Sidekiq.takes?(job.class) }.partition { |job| table?(job) }
        about_to_queue(in_tables, table: true) do
          about_to_queue(others, table: false) do
            Work.holding(ENQUEUING, handed) do
              result = yield
              handed.each { |job| queued(job, table: table?(job)) unless Sidekiq.takes?(job.class) }
              result
            end
          end
        end
      end

      # Around a call that puts these jobs on their queue and tells of it. Those
      # that can run at once are work from now on, until that is told or a
      # transaction they are in has ended without them.
      def about_to_queue(jobs, table:)
        probe = Service.current
        return yield if jobs.empty? || !probe&.connected?

        finish = nil
        Work.uninterrupted { finish = probe.jobs.about_to_queue(jobs.map(&:job_id), soon(jobs, probe.jobs.now)) }
        result = yield
        once_settled(table, finish)
        finish = nil
        result
      ensure
        finish&.call
      end

      def queued(job, table:)
        return unless job.successfully_enqueued? && job.enqueue_error.nil?

        # Read now: a job queued again has these set back to what they were.
        found = named(job)
        at = job.scheduled_at && Job.due(job.scheduled_at)
        after_commit(table) { Service.current&.jobs&.queued(found, at:) }
      end

      # Takes jobs off Solid Queue, which is what the block does: those with
      # these ids in its table.
      def cancelling(ids)
        probe = Service.current
        return yield unless probe&.connected?

        rows = Postgres.quietly { ::SolidQueue::Job.where(id: ids).order(:id).pluck(:queue_name, :class_name, :active_job_id) }
        yield.tap { after_commit(true) { rows.each { |row| probe.jobs.cancelled(Job.new(*row)) } } }
      end

      # As Active Job names a queue that has no name.
      def queue(name) = name.to_s.empty? ? "default" : name

      private

      def table?(job) = TABLES.include?(job.class.queue_adapter_name.to_s)

      def named(job) = Job.new(queue(job.queue_name), job.class.name || "job", job.job_id)

      # Those of these jobs that are not for later, each with its trace.
      def soon(jobs, now)
        jobs = jobs.reject { |job| job.scheduled_at && Job.due(job.scheduled_at) - now >= 1 }
        jobs.map { |job| [named(job), Trace.current] }
      end

      def once_settled(table, finish)
        if table && defined?(::ActiveRecord) && ::ActiveRecord.respond_to?(:all_open_transactions)
          open = ::ActiveRecord.all_open_transactions
          open.each { |transaction| transaction.after_rollback(&finish) }
          Thread.current[ENDING]&.push(finish) unless open.empty?
        end
        after_commit(table, &finish)
      end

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

    # Runs what a queue has handed back.
    module Execute
      def execute(data)
        probe = Service.current
        return super unless probe&.connected?

        job = Job.new(ActiveJob.queue(data["queue_name"]), data["job_class"], data["job_id"])
        # Sidekiq's worker has told of it by now.
        return super if Thread.current[Jobs::RUNNING]&.job&.key == job.key

        # One that is run where it was to be queued never is: it is part of what
        # queues it, as with perform_now.
        return super if Thread.current[ENQUEUING]&.reject! { |one| one.job_id == job.id }

        probe.jobs.await_queued(job.id)
        probe.jobs.run(job, trace: Trace.parse(data[TRACE])) { super }
      end
    end

    # The outermost transaction of a thread. It can end with none of its
    # callbacks called: a record's own raised first, or the connection is gone.
    module Transactions
      def within_new_transaction(...)
        return super if Thread.current[ENDING]

        ending = []
        begin
          Work.holding(ENDING, ending) { super }
        ensure
          ending.each(&:call)
        end
      end
    end

    # What Solid Queue queues by itself, a recurring task or what a batch ends
    # with, comes to it without Active Job.
    module SolidQueue
      def enqueue(job, ...)
        handed = Thread.current[ENQUEUING]
        unless handed&.any? { |one| one.equal?(job) }
          return ActiveJob.about_to_queue([job], table: true) do
            Taking.now { super }.tap { ActiveJob.queued(job, table: true) }
          end
        end

        taken = Taking.now { super }
        unless taken.persisted?
          # A duplicate it dropped, though Active Job calls it enqueued.
          handed.delete_if { |one| one.equal?(job) }
        end
        taken
      end

      def enqueue_all(...) = Taking.now { super }
    end

    # Whether the calling thread is putting jobs on Solid Queue. One that is
    # dropped meanwhile never was on it.
    module Taking
      KEY = :spul_taking

      def self.now(&) = Work.holding(KEY, true, &)
    end

    # A job on Solid Queue that goes before it starts, whether the application
    # takes it off or the queue drops it once due. One that a worker has, or
    # that failed for good, is off it already.
    module Waiting
      def destroy
        return super if Thread.current[Taking::KEY] || !Service.current&.connected? || spul_started?

        ActiveJob.cancelling([id]) { super }
      end

      private

      def spul_started? = Postgres.quietly { finished? || claimed? || failed? }
    end

    # Many at once.
    module DiscardAll
      private

      def discard_jobs(ids) = type == :failed ? super : ActiveJob.cancelling(ids) { super }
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
      Constants.on("ActiveRecord::ConnectionAdapters::TransactionManager") { |transactions| transactions.prepend(Transactions) }
      Constants.on("SolidQueue::Job") do |job|
        job.singleton_class.prepend(SolidQueue)
        job.prepend(Waiting)
      end
      Constants.on("SolidQueue::Execution") { |execution| execution.singleton_class.prepend(DiscardAll) }
      Constants.on("ActiveJob::Execution") { |execution| execution.prepend(Execution) }
      Constants.on("ActiveJob::Execution::ClassMethods") { |methods| methods.prepend(Execute) }
    end
  end
end
