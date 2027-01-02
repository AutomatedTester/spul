# frozen_string_literal: true

require "minitest/autorun"
require "tmpdir"
require_relative "fake_daemon"
require_relative "postgres_server"

# Active Job on Solid Queue, with the web server and the job runner in
# processes of their own, as a Rails application runs them.
class ActiveJobTest < Minitest::Test
  TRACE = "00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01"
  ID = "a21624277586e6a45bcb144877366f07"
  APP = File.expand_path("rails_app.rb", __dir__)
  START = FakeDaemon::START

  # Every process of one service, as the daemon sees them.
  class Processes
    attr_reader :peers

    def initialize(daemon)
      @peers = []
      @accepting = Thread.new { loop { @peers << daemon.accept } }
      @accepting.report_on_exception = false
    end

    def bodies(kind) = @peers.dup.flat_map(&:messages).select { |m| m.dig("body", "kind") == kind }

    # Waits until `count` records of jobs in this phase have arrived.
    def wait_for(phase, count = 1)
      Timeout.timeout(20, nil, "no #{phase} job: #{bodies("job")}") do
        sleep 0.02 until bodies("job").count { |m| m["body"]["phase"] == phase } >= count
      end
      bodies("job").select { |m| m["body"]["phase"] == phase }
    end
  end

  # Yields what does a line of Ruby in the web server, its connection, and
  # the job runner's processes.
  def running(mode, more = {})
    skip PostgresServer.missing if PostgresServer.missing && !more["DATABASE_URL"]
    skip "no fork here" if mode == "fork" && !Process.respond_to?(:fork)
    env = { "MODE" => mode, **more }
    env["DATABASE_URL"] ||= PostgresServer.database("jobs_#{rand(1_000_000_000)}")
    runner = FakeDaemon.new(clock: "virtual", seed: 0)
    # Rails takes a while to load, so both load at once.
    runner.start(nil, file: APP, args: ["jobs"], env:)
    jobs = Processes.new(runner)
    FakeDaemon.run(nil, file: APP, args: ["web"], env:) do |web, peer|
      assert_equal %w[ready loaded], [web.line(60), runner.line(60)]
      runner.go_on
      done = 0
      # Does it, and waits until all that the probe says of it has arrived.
      act = lambda do |line|
        web.go_on("#{line}; SpulProbe.declare('done #{done += 1}').call")
        assert_equal "did it", web.line
        peer.wait_for("the end of #{line}") { |m| m["items"]&.any? { |i| i["id"] == "done #{done}" } }
      end
      yield act, peer, jobs
    end
  ensure
    runner&.end_politely
    runner&.stop
  end

  def queued(peer) = peer.messages.filter_map { |m| m["body"] }.select { |b| b["phase"] == "queued" }

  # What the job runner recorded of the jobs of one class, or of one job.
  def steps(jobs, name, id = nil)
    jobs.bodies("job").map { |m| m["body"] }.select { |b| b["job"] == name && [nil, b["id"]].include?(id) }.map { |b| b["phase"] }
  end

  # Rails' own default for its jobs, where the clock is the probe's too.
  %w[fork async].each do |mode|
    define_method(:"test_a_job_in_sqlite_is_tried_again_once_the_clock_gets_there_#{mode}") do
      Dir.mktmpdir do |dir|
        running(mode, "DATABASE_URL" => "sqlite3:#{dir}/jobs.sqlite3?timeout=5000") do |act, web, jobs|
          act.call("SpulProbe::Trace.in(SpulProbe::Trace.parse('#{TRACE}')) { ReceiptJob.perform_later(fails: true) }")
          # In about ten minutes, as Active Job has it.
          due = jobs.wait_for("queued").first.dig("body", "due_ms")
          act.call("TimeJob.perform_later")
          jobs.wait_for("finished", 1)
          jobs.peers.dup.each { |peer| peer.ask("clock.advance", to_ms: due) }
          receipts = jobs.wait_for("finished", 2).select { |m| m["body"]["job"] == "ReceiptJob" }
          assert_equal [ID], receipts.map { |m| m["origin"]["trace_id"] }
          # The jobs' own queries, and not those of the queue.
          assert_equal ["SELECT datetime('now')", "SELECT 'sent'"], jobs.bodies("query").map { |m| m["body"]["statement"] }.grep(/\ASELECT/)
        end
      end
    end
  end

  %w[fork async].each do |mode|
    define_method(:"test_a_job_runs_in_the_trace_it_was_queued_in_#{mode}") do
      running(mode) do |act, web, jobs|
        act.call("SpulProbe::Trace.in(SpulProbe::Trace.parse('#{TRACE}')) { ReceiptJob.perform_later }")
        finished = jobs.wait_for("finished").first
        assert_equal ID, finished["origin"]["trace_id"]
        queued = web.messages.find { |m| m.dig("body", "phase") == "queued" }
        id = queued["body"]["id"]
        assert_equal({ "kind" => "job", "phase" => "queued", "queue" => "default", "job" => "ReceiptJob", "id" => id }, queued["body"])
        assert_equal [["started", id], ["finished", id]], jobs.bodies("job").map { |m| m["body"].values_at("phase", "id") }
        assert_equal ID, queued["origin"]["trace_id"]
        web.wait_for("the job waiting") do |m|
          m["items"] == [{ "kind" => "job", "id" => "default #{id}", "detail" => "ReceiptJob", "queued" => true, "trace_id" => ID }]
        end
        # The queue's own go unseen, however often it looked for work.
        assert_equal [["SELECT 'sent'", ID]], jobs.bodies("query").map { |m| [m["body"]["statement"], m["origin"]["trace_id"]] }
        assert_empty(jobs.peers.flat_map(&:messages).select { |m| m["type"] == "escaped" })
      end
    end

    define_method(:"test_a_job_that_fails_waits_for_the_clock_to_run_again_#{mode}") do
      running(mode) do |act, _web, jobs|
        act.call("ReceiptJob.perform_later(fails: true)")
        failed = jobs.wait_for("failed").first["body"]
        assert_equal "the provider is down", failed["error"]
        again = jobs.wait_for("queued")
        assert_equal 1, again.size
        due = again.first["body"]["due_ms"]
        worker = jobs.peers.find { |p| p.messages.include?(again.first) }
        assert(worker.messages.none? { |m| m["next_due_ms"] }, "the daemon has its time from the record")
        assert_in_delta START + 600_000, due, 100_000, "ten minutes, and what Active Job adds at random"
        assert_equal 1, jobs.wait_for("started").size

        # Its own clock first, before another process can give it the job.
        [worker, *jobs.peers].uniq.each { |p| p.ask("clock.advance", to_ms: due) }
        waiting = worker.wait_for("the job waiting") { |m| m["items"]&.any? { |i| i["queued"] } }
        assert_equal "default #{failed["id"]}", waiting["items"].first["id"]
        assert_equal failed["id"], jobs.wait_for("finished").first["body"]["id"]
        assert_equal 2, jobs.wait_for("started").size
      end
    end

    define_method(:"test_a_queue_looks_for_jobs_as_soon_as_the_clock_has_moved_#{mode}") do
      # By itself it would look again long after `wait_for` has given up.
      running(mode, "EVERY" => "600") do |act, _web, jobs|
        act.call("NoteJob.set(wait: 10.minutes).perform_later")
        # Both are up, so what they find next is the clock's doing.
        act.call("Thread.pass until SolidQueue::Process.where(kind: %w[Dispatcher Worker]).count == 2")
        jobs.peers.dup.each { |p| p.advance(600_000) }
        jobs.wait_for("finished")
        assert_equal %w[started finished], steps(jobs, "NoteJob")
      end
    end
  end

  def test_a_job_is_due_exactly_when_its_queue_can_find_it
    running("async") do |act, web, jobs|
      # A float of seconds holds neither of these times exactly.
      web.advance(7)
      act.call("NoteJob.perform_later")
      web.wait_for("the job waiting") { |m| m["items"]&.any? { |i| i["queued"] } }
      refute queued(web).last.key?("due_ms")
      web.advance(1001)
      act.call("ActiveJob.perform_all_later(NoteJob.new.set(wait: 5.seconds))")
      assert_equal START + 6001, queued(web).last["due_ms"]
      jobs.peers.dup.each { |p| p.advance(6001) }
      jobs.wait_for("finished", 2)
    end
  end

  def test_a_job_taken_off_its_queue_is_cancelled
    running("async") do |act, web, jobs|
      act.call("$one, *$two = Array.new(4) { NoteJob.set(wait: 1.hour).perform_later }")
      act.call("SolidQueue::Job.find_by(active_job_id: $one.job_id).discard")
      act.call("SolidQueue::Job.find_by(active_job_id: $two.pop.job_id).destroy")
      act.call("SolidQueue::ScheduledExecution.discard_all_in_batches")
      act.call("ActiveRecord::Base.transaction { SolidQueue::Job.find(NoteJob.set(wait: 1.hour).perform_later.provider_job_id).discard; raise ActiveRecord::Rollback }")
      ids = queued(web).map { |b| b["id"] }
      assert_equal 4, ids.uniq.size
      cancelled = web.messages.filter_map { |m| m["body"] }.select { |b| b["phase"] == "cancelled" }
      assert_equal ids.sort, cancelled.map { |b| b["id"] }.sort
      assert_equal({ "kind" => "job", "phase" => "cancelled", "queue" => "default", "job" => "NoteJob", "id" => ids.first }, cancelled.first)
      web.advance(3_700_000)
      assert(web.messages.none? { |m| m["items"]&.any? { |i| i["kind"] == "job" } }, "none is ever work")

      # One that has failed for good is over: it is not called off any more.
      act.call("ReceiptJob.perform_later(Gone.new)")
      act.call("Thread.pass until SolidQueue::FailedExecution.exists?; SolidQueue::FailedExecution.discard_all_in_batches")
      assert_equal 4, web.messages.count { |m| m.dig("body", "phase") == "cancelled" }
    end
  end

  def test_a_job_its_queue_drops_is_cancelled
    running("async") do |act, web, jobs|
      # Two of one kind at once: the second is not taken, or is dropped once due.
      act.call("OnceJob.perform_later('a'); OnceJob.perform_later('a')")
      assert_equal 1, queued(web).size
      act.call("OnceJob.set(wait: 1.minute).perform_later('b'); OnceJob.set(wait: 1.minute).perform_later('b')")
      jobs.wait_for("finished")
      jobs.peers.dup.each { |p| p.advance(60_000) }
      jobs.wait_for("cancelled")
      jobs.wait_for("finished", 2)
      assert_equal %w[cancelled finished finished started started], steps(jobs, "OnceJob").sort
    end
  end

  def test_a_job_may_be_due_at_a_date_and_time
    running("async") do |act, web, _jobs|
      act.call("ActiveJob.perform_all_later(NoteJob.new.set(wait_until: DateTime.now + 1))")
      assert_equal START + 86_400_000, queued(web).last["due_ms"]
    end
  end

  def test_the_jobs_solid_queue_queues_itself
    running("async", "RECURRING" => "1") do |act, _web, jobs|
      act.call("SolidQueue::Batch.enqueue(on_finish: ReceiptJob) { StepsJob.perform_later }")
      Timeout.timeout(10) { sleep 0.02 until steps(jobs, "NoteJob").include?("queued") }
      id = jobs.bodies("job").map { |m| m["body"] }.find { |b| b["job"] == "NoteJob" && b["phase"] == "queued" }["id"]
      Timeout.timeout(10) { sleep 0.02 until steps(jobs, "NoteJob", id).last == "finished" }
      assert_equal %w[queued started finished], steps(jobs, "NoteJob", id).sort_by { |s| %w[queued started finished].index(s) }

      # The batch's own job is queued once the batch's last has gone on and ended.
      Timeout.timeout(10) { sleep 0.02 until steps(jobs, "StepsJob") == %w[started queued failed] }
      jobs.peers.dup.each { |p| p.advance(5000) }
      Timeout.timeout(10) { sleep 0.02 until steps(jobs, "ReceiptJob").last == "finished" }
      assert_equal %w[finished queued started], steps(jobs, "ReceiptJob").sort
      assert_equal %w[started queued failed started finished], steps(jobs, "StepsJob")
      assert_equal "the provider is down", jobs.wait_for("failed").first["body"]["error"]
    end
  end

  def test_a_job_whose_record_is_gone_has_failed
    running("async") do |act, _web, jobs|
      act.call("NoteJob.perform_later(Gone.new)")
      assert_includes jobs.wait_for("failed").first["body"]["error"], "no such record"
      assert_equal %w[started failed], steps(jobs, "NoteJob")
    end
  end

  # A worker can start one as soon as its transaction is committed. The daemon
  # holds that back until it is said to be queued, if it was work before.
  def test_a_job_is_work_before_a_worker_can_have_it
    running("async") do |act, web, _jobs|
      act.call("NoteJob.enqueue_after_transaction_commit = false")
      waits = ->(m) { m["items"]&.any? { |i| i["queued"] } }
      act.call("NoteJob.set(wait: 1.hour).perform_later")
      refute web.messages.any?(&waits), "not one for later"
      act.call("NoteJob.perform_later")
      asked = web.messages.index { |m| m.dig("body", "statement").to_s.match?(/INSERT INTO "solid_queue_ready/) }
      assert_operator web.messages.index(&waits), :<, asked
      SETTLED.each do |line|
        from = web.messages.size
        act.call(line)
        inside = web.messages.drop(from).find { |m| m["items"]&.any? { |i| i["id"] == "inside" } }
        assert waits.call(inside), "until #{line} has ended"
        ended = web.messages.reverse.find { |m| m["items"] }["items"]
        assert_equal queued(web).count { |b| !b["due_ms"] }, ended.count { |i| i["queued"] }, "after #{line}"
      end
    end
  end

  INSIDE = "NoteJob.perform_later; SpulProbe.declare('inside').call"
  SETTLED = [
    "ActiveRecord::Base.transaction { #{INSIDE} }",
    "ActiveRecord::Base.transaction { #{INSIDE}; raise ActiveRecord::Rollback }",
    "ActiveRecord::Base.transaction { ActiveRecord::Base.transaction(requires_new: true) { #{INSIDE}; raise ActiveRecord::Rollback } }",
    "ActiveRecord::Base.transaction { ActiveRecord::Base.transaction(requires_new: true) { #{INSIDE} } }"
  ].freeze

  # Rails then calls none of the transaction's callbacks.
  def test_a_job_does_not_outlast_a_transaction_that_breaks_off
    running("async") do |act, web, _jobs|
      act.call("NoteJob.enqueue_after_transaction_commit = false")
      act.call("ActiveRecord::Schema.define { create_table(:orders) }; class Order < ActiveRecord::Base; after_rollback { raise 'no' }; end")
      [
        "ActiveRecord::Base.transaction { Order.create!; #{INSIDE}; raise ActiveRecord::Rollback } rescue p",
        "ActiveRecord::Base.transaction { #{INSIDE}; c = ActiveRecord::Base.connection; PG.connect(ENV['DATABASE_URL']).exec(\"SELECT pg_terminate_backend(\#{c.select_value('SELECT pg_backend_pid()')})\") } rescue p"
      ].each do |line|
        from = web.messages.size
        act.call(line)
        assert(web.messages.drop(from).any? { |m| m["items"]&.any? { |i| i["queued"] } }, "work inside #{line}")
        ended = web.messages.reverse.find { |m| m["items"] }["items"]
        assert_empty ended.select { |i| i["queued"] }, "after #{line}"
      end
      assert_empty queued(web)
    end
  end

  # Active Job's own adapters, in one process: threads of its own can start a
  # job before it is said to be queued, and `inline` runs it where it is.
  { async: [%w[queued started finished]], inline: [] }.each do |adapter, each|
    define_method(:"test_no_job_is_left_waiting_on_the_#{adapter}_adapter") do
      script = <<~RUBY
        require "active_job"
        ActiveJob::Base.logger = nil
        ActiveJob::Base.queue_adapter = :#{adapter}
        RAN = Queue.new
        class AJob < ActiveJob::Base
          def perform = RAN << 1
        end
        20.times { AJob.perform_later }
        20.times { RAN.pop }
        ActiveJob::Base.queue_adapter.shutdown if #{adapter == :async}
        SpulProbe.declare("end").call
      RUBY
      FakeDaemon.run(script) do |_daemon, peer|
        ended = peer.wait_for("end") { |m| m["items"]&.any? { |i| i["id"] == "end" } }
        assert_equal ["end"], ended["items"].map { |i| i["id"] }
        jobs = peer.messages.filter_map { |m| m["body"] }.group_by { |b| b["id"] }
        assert_equal each, jobs.values.map { |steps| steps.map { |b| b["phase"] } }.uniq
      end
    end
  end

  def test_a_job_whose_transaction_is_rolled_back_was_never_queued
    running("async") do |act, web, _jobs|
      act.call("ReceiptJob.enqueue_after_transaction_commit = false")
      act.call("ActiveRecord::Base.transaction { ReceiptJob.perform_later; raise ActiveRecord::Rollback }")
      act.call("SpulProbe.declare('rolled back').call")
      act.call("ActiveRecord::Base.transaction { ReceiptJob.perform_later; SpulProbe.declare('inside').call }")
      seen = web.messages.filter_map { |m| m.dig("body", "phase") || (m["items"]&.map { |i| i["id"] } || []).find { |i| ["rolled back", "inside"].include?(i) } }
      assert_equal ["rolled back", "inside", "queued"], seen
      # Queued from no request and no job, the row is still the application's.
      assert(web.messages.any? { |m| m.dig("body", "statement")&.start_with?('INSERT INTO "solid_queue_jobs"') })
    end
  end

  def test_a_job_is_queued_once_its_transaction_is_committed
    running("async") do |act, web, _jobs|
      act.call("ReceiptJob.enqueue_after_transaction_commit = true")
      act.call("ActiveRecord::Base.transaction { ReceiptJob.perform_later; raise ActiveRecord::Rollback }")
      act.call("ActiveRecord::Base.transaction { ReceiptJob.set(queue: :mail).perform_later; SpulProbe.declare('inside').call }")
      act.call("ActiveJob.perform_all_later(ReceiptJob.new, [ReceiptJob.new])")
      act.call("ReceiptJob.perform_now")
      seen = web.messages.filter_map { |m| m.dig("body", "phase") && m["body"]["queue"] || (m["items"]&.any? { |i| i["id"] == "inside" } && "inside") }
      assert_equal %w[inside mail default default], seen
    end
  end
end
