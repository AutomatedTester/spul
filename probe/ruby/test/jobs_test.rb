# frozen_string_literal: true

require "minitest/autorun"
require_relative "fake_daemon"

class JobsTest < Minitest::Test
  def work(peer) = peer.messages.select { |m| m["type"] == "work" }.map { |m| m["items"].map { |i| [i["id"], i["queued"]] } }

  def phases(peer) = peer.messages.filter_map { |m| m["body"]&.values_at("phase", "id") }

  def test_a_job_is_never_idle_between_waiting_and_running
    script = <<~RUBY
      job = SpulProbe.job(:mail, :receipt, 7).queued
      p job.run { 5 }
      SpulProbe.declare("end").call
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      assert_equal "5", daemon.line
      peer.wait_for("end") { |m| m["items"]&.any? { |i| i["id"] == "end" } }
      assert_equal [[], [["mail 7", true]], [["mail 7", true], ["mail 7", nil]], [["mail 7", nil]], [], [["end", nil]]], work(peer).first(6)
      assert_equal [%w[queued 7], %w[started 7], %w[finished 7]], phases(peer)
    end
  end

  def test_a_worker_may_claim_a_job_before_it_is_said_to_be_queued
    script = <<~RUBY
      job = SpulProbe.job("mail", "receipt", 7)
      job.run { Thread.new { job.queued }.join }
      SpulProbe.declare("end").call
    RUBY
    FakeDaemon.run(script) do |_daemon, peer|
      ended = peer.wait_for("end") { |m| m["items"]&.any? { |i| i["id"] == "end" } }
      assert_equal 1, ended["items"].size, "it does not wait"
      assert_equal [%w[started 7], %w[queued 7], %w[finished 7]], phases(peer)
    end
  end

  def test_a_job_waits_on_when_calls_to_queue_it_again_fail_at_once
    script = <<~RUBY
      job = SpulProbe.job("mail", "receipt", 7).queued
      jobs = SpulProbe::Service.current.jobs
      begin
        jobs.queuing([7], [[job, nil]]) { jobs.queuing([7], [[job, nil]]) { raise "no queue" } }
      rescue RuntimeError
        SpulProbe.declare("end").call
      end
    RUBY
    FakeDaemon.run(script) do |_daemon, peer|
      ended = peer.wait_for("end") { |m| m["items"]&.any? { |i| i["id"] == "end" } }
      assert_equal ["mail 7", "end"], ended["items"].map { |i| i["id"] }
      assert_equal [%w[queued 7]], phases(peer)
    end
  end

  def test_a_job_waits_for_the_thread_that_queues_it_but_not_for_its_own
    script = <<~RUBY
      jobs = SpulProbe::Service.current.jobs
      took = -> { from = Process.clock_gettime(Process::CLOCK_MONOTONIC, :millisecond); jobs.await_queued(7); Process.clock_gettime(Process::CLOCK_MONOTONIC, :millisecond) - from }
      jobs.queuing([7], []) { p [took.call < 500, Thread.new(&took).value >= 900] }
      p took.call < 500
    RUBY
    FakeDaemon.run(script, clock: "real") do |daemon, _peer|
      assert_equal ["[true, true]", "true"], [daemon.line, daemon.line]
    end
  end

  def test_a_job_that_queues_itself_again_waits_again
    script = <<~RUBY
      job = SpulProbe.job("mail", "receipt", 7)
      job.run { job.queued }
      SpulProbe.declare("end").call
    RUBY
    FakeDaemon.run(script) do |_daemon, peer|
      ended = peer.wait_for("end") { |m| m["items"]&.any? { |i| i["id"] == "end" } }
      assert_equal [["mail 7", true], ["end", nil]], ended["items"].map { |i| i.values_at("id", "queued") }
    end
  end

  def test_a_job_for_later_and_one_called_off
    script = <<~RUBY
      soon = SpulProbe.job("mail", "receipt", 1).queued(at: Time.now + 1)
      off = SpulProbe.job("mail", "receipt", 2).queued
      off.cancelled
      SpulProbe.job("mail", "receipt", 3).queued(at: Time.now + 1).cancelled
      puts "ready"
      $stdin.gets
      soon.run { nil }
      SpulProbe.declare("end").call
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      assert_equal "ready", daemon.line
      peer.advance(1000)
      daemon.go_on
      peer.wait_for("end") { |m| m["items"]&.any? { |i| i["id"] == "end" } }
      assert_equal [[], [["mail 2", true]], [], [["mail 1", true]], [["mail 1", true], ["mail 1", nil]], [["mail 1", nil]], [], [["end", nil]]], work(peer).first(8)
      assert_equal [%w[queued 1], %w[queued 2], %w[cancelled 2], %w[queued 3], %w[cancelled 3], %w[started 1], %w[finished 1]], phases(peer)
      assert_equal [FakeDaemon::START + 1000, nil, nil], peer.messages.filter_map { |m| m["body"] }.first(3).map { |b| b["due_ms"] }
    end
  end

  def test_a_job_that_fails_raises_its_error_and_can_be_queued_again
    script = <<~RUBY
      job = SpulProbe.job("mail", "receipt", 7).queued
      begin
        job.run { raise ArgumentError, "" }
      rescue ArgumentError => e
        p e.class
      end
      job.queued
      job.run { throw :stopped } rescue p($!.class)
      begin
        SpulProbe.job("mail", "", 7)
      rescue ArgumentError
        puts "refused"
      end
      SpulProbe.declare("end").call
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      assert_equal %w[ArgumentError UncaughtThrowError refused], Array.new(3) { daemon.line }
      ended = peer.wait_for("end") { |m| m["items"]&.any? { |i| i["id"] == "end" } }
      assert_equal 1, ended["items"].size
      failed = peer.messages.filter_map { |m| m["body"] }.select { |b| b["phase"] == "failed" }
      assert_equal ["ArgumentError", "uncaught throw :stopped"], failed.map { |b| b["error"] }
      assert_equal %w[queued started failed queued started failed], phases(peer).map(&:first)
    end
  end

  def test_a_job_that_is_interrupted_is_over
    script = <<~RUBY
      require "timeout"
      job = SpulProbe.job("mail", "receipt", 7)
      begin
        Timeout.timeout(0.05) { job.run { $stdin.read } }
      rescue Timeout::Error
        puts "interrupted"
      end
      40.times do
        Timeout.timeout(0.001) { loop { job.run { nil } } }
      rescue Timeout::Error
        nil
      end
      SpulProbe.declare("end").call
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      assert_equal "interrupted", daemon.line
      ended = peer.wait_for("end") { |m| m["items"]&.any? { |i| i["id"] == "end" } }
      assert_equal 1, ended["items"].size
      each = phases(peer).map(&:first).tally
      assert_equal each["started"], each["finished"].to_i + each["failed"]
    end
  end

  # The first thing a run makes is the note of what goes wrong in it.
  def test_an_interrupt_before_a_job_has_started_is_raised_as_it_is
    script = <<~RUBY
      require "timeout"
      job = SpulProbe.job("mail", "receipt", 7)
      late = Module.new { def new(*) = raise(Timeout::Error, "too late") }
      SpulProbe::Jobs::Run.singleton_class.prepend(late)
      begin
        job.run { nil }
      rescue Exception => e
        puts "\#{e.class}: \#{e.message}"
      end
      SpulProbe.declare("end").call
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      assert_equal "Timeout::Error: too late", daemon.line
      peer.wait_for("end") { |m| m["items"]&.any? { |i| i["id"] == "end" } }
      assert_empty phases(peer)
    end
  end

  # Whatever the probe has just called when an interrupt comes, it is raised as
  # it is, and the job around it is the one that runs again.
  def test_an_interrupt_anywhere_in_a_job_leaves_the_one_around_it_running
    script = <<~'RUBY'
      require "timeout"
      outer, inner = [1, 2].map { |id| SpulProbe.job("mail", "receipt", id) }
      seen = -> { [Thread.current[:spul_job]&.job&.id, SpulProbe::Trace.current&.header] }
      trace = SpulProbe::Trace.parse("00-#{"a" * 32}-#{"b" * 16}-01")
      wrong = []
      points = nil
      0.step do |stop|
        points = 0
        interrupt = TracePoint.new(:call, :c_return) do |at|
          next unless at.path.end_with?("spul_probe/jobs.rb", "spul_probe/trace.rb")

          points += 1
          Thread.current.raise(Timeout::Error, "too late") if points == stop + 1
        end
        SpulProbe::Trace.in(trace) do
          outer.run do
            before = seen.call
            begin
              interrupt.enable(target_thread: Thread.current) { inner.run { nil } }
            rescue Exception => e
              wrong << [stop, e.class, e.message] unless e.is_a?(Timeout::Error)
            end
            wrong << [stop, before, seen.call] unless before == seen.call
          end
        end
        break if points <= stop
      end
      puts "#{points > 10} #{wrong}"
      SpulProbe.declare("end").call
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      assert_equal "true []", daemon.line
      ended = peer.wait_for("end") { |m| m["items"]&.any? { |i| i["id"] == "end" } }
      assert_equal 1, ended["items"].size
    end
  end

  def test_without_a_daemon_the_job_only_runs
    out = IO.popen({ "RUBYLIB" => FakeDaemon::LIB, "RUBYOPT" => "-rspul_probe" }, [RbConfig.ruby, "-e", 'p SpulProbe.job("q", "k", 1).queued.run { 3 }'], &:read)
    assert_equal "3\n", out
  end
end
