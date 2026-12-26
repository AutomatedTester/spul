# frozen_string_literal: true

require "minitest/autorun"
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

    def wait_for_process = Timeout.timeout(20) { sleep 0.02 until @peers.any? }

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
    skip PostgresServer.missing if PostgresServer.missing
    skip "no fork here" if mode == "fork" && !Process.respond_to?(:fork)
    env = { "DATABASE_URL" => PostgresServer.database("jobs_#{rand(1_000_000_000)}"), "MODE" => mode, **more }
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

  # What the job runner recorded of the jobs of one class, or of one job.
  def steps(jobs, name, id = nil)
    jobs.bodies("job").map { |m| m["body"] }.select { |b| b["job"] == name && [nil, b["id"]].include?(id) }.map { |b| b["phase"] }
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
        assert_equal 1, jobs.wait_for("queued").size
        worker = jobs.peers.find { |p| p.messages.any? { |m| m.dig("body", "phase") == "queued" } }
        due = worker.wait_for("the retry's time") { |m| m["type"] == "work" && m["next_due_ms"] && m["items"].empty? }["next_due_ms"]
        assert_in_delta START + 600_000, due, 100_000, "ten minutes, and what Active Job adds at random"
        assert_equal 1, jobs.wait_for("started").size

        jobs.peers.each { |p| p.ask("clock.advance", to_ms: due) }
        waiting = worker.wait_for("the job waiting") { |m| m["items"]&.any? { |i| i["queued"] } }
        assert_equal "default #{failed["id"]}", waiting["items"].first["id"]
        assert_equal failed["id"], jobs.wait_for("finished").first["body"]["id"]
        assert_equal 2, jobs.wait_for("started").size
      end
    end
  end

  def test_a_job_is_due_exactly_when_its_queue_can_find_it
    running("async") do |act, web, jobs|
      jobs.wait_for_process
      # A float of seconds holds neither of these times exactly.
      web.advance(7)
      act.call("NoteJob.perform_later")
      web.wait_for("the job waiting") { |m| m["next_due_ms"].nil? && m["items"]&.any? { |i| i["queued"] } }
      web.advance(1001)
      act.call("ActiveJob.perform_all_later(NoteJob.new.set(wait: 5.seconds))")
      web.wait_for("the job's time") { |m| m["next_due_ms"] == START + 6001 }
      jobs.peers.dup.each { |p| p.advance(6001) }
      jobs.wait_for("finished", 2)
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
