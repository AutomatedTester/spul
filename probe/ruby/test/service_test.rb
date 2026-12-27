# frozen_string_literal: true

require "minitest/autorun"
require "bundler"
require "tmpdir"
require_relative "fake_daemon"

# The probe loaded into a Ruby program as Spul loads it.
class ServiceTest < Minitest::Test
  START = FakeDaemon::START

  def eval_with_probe(script, **options)
    FakeDaemon.run("require 'json'\nputs JSON.generate((#{script}))", **options) { |_daemon, _peer| nil }
              .then { |out| JSON.parse(out) }
  end

  def test_loads_no_gem_so_that_bundler_can_choose_each_version
    # Without the Bundler this test runs in, which has chosen already.
    Bundler.with_unbundled_env do
      plain = IO.popen([RbConfig.ruby, "-e", "p Gem.loaded_specs.keys"], &:read)
      assert_equal plain, FakeDaemon.run("p Gem.loaded_specs.keys") { nil }
    end
  end

  # Bootsnap takes `require "socket"` for done once the extension is loaded.
  def test_loads_the_whole_of_the_socket_library
    assert_equal [true], eval_with_probe("[Socket.respond_to?(:tcp)]")
  end

  def test_starts_without_rubygems
    assert_equal "2000\n", Bundler.with_unbundled_env { FakeDaemon.run("puts Time.now.utc.year", flags: %w[--disable-gems]) { nil } }
  end

  def test_a_class_may_have_any_methods_of_its_own
    assert_equal [12], eval_with_probe(<<~RUBY)
      class Hasher
        def self.hash(text) = text
        def self.==(one, two) = one.eql?(two)
        COST = 12
        EventMachine = 1
      end
      [Hasher::COST]
    RUBY
  end

  def test_a_subclass_may_have_an_initialize_of_its_own
    assert_equal [1, 2, Random.new(42).rand, true], eval_with_probe(<<~RUBY)
      class Moment < Time; attr_reader :x; def initialize = (super(2001); @x = 1); end
      class Dice < Random; attr_reader :x; def initialize(sides: 2) = (super(42); @x = sides); end
      [Moment.new.x, Dice.new.x, Dice.new(sides: 3).rand, Class.new(Time).new.to_i == #{START / 1000}]
    RUBY
  end

  def test_a_ractor_reads_real_time_and_says_so
    script = <<~RUBY
      Warning[:experimental] = false
      r = Ractor.new { sleep 0; srand; [Time.now.year, Time.new.year, Process.clock_gettime(Process::CLOCK_MONOTONIC) > 0, Random.new.rand < 1] }
      p r.respond_to?(:value) ? r.value : r.take
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      assert_equal [Time.now.year, Time.now.year, true, true].inspect, daemon.line
      peer.wait_for("escaped") { |m| m["type"] == "escaped" && m["api"] == "Ractor" }
    end
  end

  def test_without_its_variables_nothing_changes
    script = <<~RUBY
      SpulProbe.declare("x").call
      p SpulProbe.connected?, SpulProbe.declare("y") { 7 }, Time.now.year > 2000,
        [Time.method(:now), method(:sleep), Process.method(:clock_gettime)].any? { |m| m.source_location.to_s.include?("spul") }
    RUBY
    env = { "RUBYLIB" => FakeDaemon::LIB, "RUBYOPT" => "-rspul_probe" }
    out = IO.popen(env, [RbConfig.ruby, "-W", "-e", script], err: %i[child out], &:read)
    assert_equal "false\n7\ntrue\nfalse\n", out
  end

  def test_every_way_to_read_the_time_reads_the_clock
    out = eval_with_probe(<<~RUBY)
      require "date"
      require "time"
      { now: Time.now.to_r * 1000 == #{START}, new: Time.new.to_i, zone: Time.new(in: "+09:00").to_s, now_in: Time.now(in: "UTC").to_s,
        given: Time.new(2001, 2, 3, in: "UTC").to_s, today: Date.today.to_s, datetime: DateTime.now.new_offset(0).to_s,
        wall: Process.clock_gettime(Process::CLOCK_REALTIME, :millisecond), mono: Process.clock_gettime(Process::CLOCK_MONOTONIC),
        # Windows has no such clock.
        cpu: !defined?(Process::CLOCK_PROCESS_CPUTIME_ID) || Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID) > 0 }
    RUBY
    assert_equal(
      { "now" => true, "new" => START / 1000, "zone" => "2000-01-01 09:00:00 +0900", "now_in" => "2000-01-01 00:00:00 UTC",
        "given" => "2001-02-03 00:00:00 UTC", "today" => Time.at(START / 1000).strftime("%F"), "datetime" => "2000-01-01T00:00:00+00:00",
        "wall" => START, "mono" => 0.0, "cpu" => true }, out
    )
  end

  def test_the_time_is_exact
    script = "200.times { sleep 0.001; n = Time.now.nsec; puts(n) if n % 1_000_000 != 0 }; puts Time.now.nsec; $stdin.read"
    FakeDaemon.run(script) do |daemon, peer|
      peer.wait_until_due(1)
      peer.advance(200)
      assert_equal "200000000", daemon.line
    end
  end

  def test_what_replaces_the_time_later_still_can
    # As ActiveSupport's travel_to and Timecop do.
    assert_equal [2010, 2000], eval_with_probe(<<~RUBY)
      begin
        class << Time
          alias_method :real_now, :now
          remove_method :now
          def now = at(1_262_304_000)
        end
        a = Time.now.year
        class << Time
          remove_method :now
          alias_method :now, :real_now
        end
        [a, Time.now.utc.year]
      end
    RUBY
  end

  def test_sleep_follows_the_clock_and_a_timeout_does_not
    script = <<~RUBY
      require "timeout"
      begin
        Timeout.timeout(0.05) { sleep 60 }
      rescue Timeout::Error
        puts "timed out"
      end
      p sleep(0), Kernel.sleep(1.4), Time.now.to_f * 1000 - #{START}
      begin
        sleep(-1)
      rescue ArgumentError
        puts "refused"
      end
      $stdin.read
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      assert_equal "timed out", daemon.line
      peer.wait_until_due(1400)
      assert_equal({ "now_ms" => START + 1400, "fired" => 1, "pending" => 0, "next_due_ms" => nil }, peer.advance(1400)["result"])
      assert_equal %w[0 1 1400.0 refused], Array.new(4) { daemon.line }
    end
  end

  def test_a_signal_handler_reads_the_clock_and_may_sleep
    skip "Windows has no signal to send" if Gem.win_platform?
    script = <<~RUBY
      trap(:USR1) { $stdout.write((Time.now.to_f * 1000 - #{START}).to_i, " ", sleep(0.01), "\\n") }
      Process.kill(:USR1, Process.pid)
      $stdin.read
    RUBY
    FakeDaemon.run(script) do |daemon, _peer|
      assert_equal "0 0", daemon.line
      daemon.stop
      break
    end
  end

  def test_a_signal_does_not_end_a_sleep_and_waking_its_thread_does
    skip "Windows has no signal to send" if Gem.win_platform?
    script = <<~RUBY
      trap(:USR1) { $stdout.write("signalled\n") }
      main = Thread.current
      Thread.new { $stdin.gets; Process.kill(:USR1, Process.pid); $stdin.gets; main.wakeup }
      sleep 60
      puts "woken at \#{Time.now.to_i - #{START / 1000}}"
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      peer.wait_until_due(60_000)
      daemon.go_on
      assert_equal "signalled", daemon.line
      assert_equal 1, peer.advance(1000)["result"]["pending"]
      daemon.go_on
      assert_equal "woken at 1", daemon.line
    end
  end

  def test_a_signal_handler_may_wake_a_thread_and_fork
    skip "Windows has no signal to send" if Gem.win_platform?
    script = <<~RUBY
      main = Thread.current
      trap(:USR1) { main.wakeup }
      trap(:USR2) { Process.wait(fork { puts "child \#{Time.now.to_i - #{START / 1000}}" }) }
      sleep 60
      puts "woken"
      Process.kill(:USR2, Process.pid)
      $stdin.gets
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      peer.wait_until_due(60_000)
      Process.kill(:USR1, peer.pid)
      assert_equal "woken", daemon.line
      daemon.accept
      assert_equal "child 0", daemon.line
    end
  end

  def test_a_program_that_becomes_a_daemon_connects_again
    skip "no fork here" unless Process.respond_to?(:fork)
    FakeDaemon.run("Process.daemon(true, true); sleep 1; puts 'woke'; $stdin.read") do |daemon, first|
      child = daemon.accept
      refute_equal first.pid, child.pid
      child.wait_until_due(1000)
      assert_equal 1, child.advance(1000)["result"]["fired"]
      assert_equal "woke", daemon.line
    end
  end

  def test_the_probes_thread_killed_the_service_runs_on_real_time
    script = <<~RUBY
      Thread.list.each { |t| t.kill.join unless t == Thread.current }
      sleep 0.01
      p SpulProbe.connected?
    RUBY
    FakeDaemon.run(script) { |daemon, _peer| assert_equal "false", daemon.line }
  end

  def test_each_program_of_a_service_draws_its_own_numbers
    programs = [
      %w[/app/bin/rails server], %w[/app/bin/rails jobs], %w[/x/bundle exec puma -C config/puma.rb],
      %w[/x/bundle exec --keep-file-descriptors sidekiq], ["/app/bin/jobs"]
    ]
    first_of = lambda do |(program, *args), service|
      out = nil
      Dir.mktmpdir do |dir|
        path = File.join(dir, File.basename(program))
        File.write(path, "puts rand")
        FakeDaemon.run(nil, file: path, args:, env: { "SPUL_SERVICE" => service }) { |daemon, _| out = daemon.line }
      end
      out
    end
    numbers = programs.map { |program| first_of.call(program, "shop") }
    assert_equal numbers.size, numbers.uniq.size
    assert_equal numbers.first, first_of.call(programs.first, "shop"), "wherever it is installed"
    refute_equal numbers.first, first_of.call(programs.first, "admin")
    assert_equal first_of.call(["/x/puma"], "a"), first_of.call(%w[/x/bundle exec puma], "a")
  end

  def test_random_numbers_follow_the_seed_and_the_program
    script = <<~RUBY
      begin
        require "securerandom"
        require "openssl"
        [rand, Random.rand, Random.new.rand, Random.new_seed.to_s, [*1..99].shuffle, SecureRandom.uuid, SecureRandom.hex,
         SecureRandom.random_number, OpenSSL::Random.random_bytes(8).unpack1("H*"), (srand; rand), Random.new(5).rand]
      end
    RUBY
    first = eval_with_probe(script, seed: 7)
    assert_equal first, eval_with_probe(script, seed: 7)
    assert_equal first.uniq, first
    other_seed = eval_with_probe(script, seed: 8)
    other_program = eval_with_probe(script, seed: 7, args: ["jobs"])
    assert_equal [first.last], (first & other_seed), "only what the application seeded itself"
    assert_equal [first.last], (first & other_program)
  end

  def test_a_forked_process_connects_and_draws_its_own_numbers
    skip "no fork here" unless Process.respond_to?(:fork)
    script = <<~RUBY
      2.times { |n| Process.wait(fork { puts "\#{n} \#{Process.pid} \#{rand} \#{Time.now.to_i}"; sleep 1; puts Time.now.to_i; $stdin.gets }) }
      puts "p \#{Process.pid} \#{rand} \#{Time.now.to_i}"
    RUBY
    runs = Array.new(2) do
      lines = []
      FakeDaemon.run(script) do |daemon, parent|
        2.times do
          child = daemon.accept(now: START + 5000)
          refute_equal parent.pid, child.pid
          lines << daemon.line.split
          assert_equal child.pid.to_s, lines.last[1]
          assert_equal((START / 1000) + 5, lines.last[3].to_i, "the clock where the daemon has it")
          child.wait_until_due(6000)
          child.advance(6000)
          daemon.go_on
          assert_equal ((START / 1000) + 6).to_s, daemon.line
        end
        lines << daemon.line.split
      end
      lines.map { |l| l[2] }
    end
    assert_equal runs[0], runs[1]
    assert_equal 3, runs[0].uniq.size
  end

  def test_a_forked_process_the_daemon_does_not_welcome_runs_on_real_time
    skip "no fork here" unless Process.respond_to?(:fork)
    FakeDaemon.run("$stdin.gets; Process.wait(fork { sleep 0.01; puts 'done' }); puts 'parent'") do |daemon, _peer|
      daemon.refuse_more
      assert_equal %w[done parent], [daemon.line, daemon.line]
    end
  end

  def test_the_daemon_gone_the_service_runs_on_real_time
    FakeDaemon.run("sleep 0.05; puts 'woke'; sleep 0.01; puts 'again'") do |daemon, peer|
      peer.wait_until_due(50)
      peer.close
      assert_equal %w[woke again], [daemon.line, daemon.line]
    end
  end

  def test_declared_work_lasts_until_it_ends
    script = <<~RUBY
      finished = SpulProbe.declare("email", detail: "to Sam")
      SpulProbe.declare("sweep") { finished.call; finished.call }
      SpulProbe.declare("") rescue puts("refused")
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      assert_equal "refused", daemon.line
      daemon.finish
      email = { "kind" => "other", "id" => "email", "detail" => "to Sam" }
      sweep = { "kind" => "other", "id" => "sweep", "periodic" => true }
      peer.wait_for("the end") { |m| m["items"] == [sweep] }
      assert_equal [[], [email], [email, sweep], [sweep], []],
                   peer.messages.select { |m| m["type"] == "work" }.map { |m| m["items"] }
    end
  end

  def test_timers_the_clock_cannot_take_over_are_reported_once
    script = <<~RUBY
      module EventMachine; end
      puts "ok"
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      assert_equal "ok", daemon.line
      daemon.finish
      escaped = peer.messages.select { |m| m["type"] == "escaped" }
      assert_equal [{ "type" => "escaped", "api" => "EventMachine", "detail" => "its timers run on real time" }], escaped
    end
  end

  def test_a_scheduled_task_is_reported_unless_a_job_runner_set_it
    script = <<~RUBY
      require "concurrent"
      # As if from the gem's own file.
      turns = Queue.new
      eval("Concurrent::TimerTask.new(execution_interval: 0.01) { turns << 1 }.execute", binding, "/gems/solid_queue-1.0.0/lib/x.rb")
      3.times { turns.pop }
      SpulProbe.declare("turned").call
      puts Concurrent::ScheduledTask.execute(0.01) { 5 }.value
      Concurrent::ScheduledTask.new(1) { }
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      assert_equal "5", daemon.line, "it runs, on real time"
      daemon.finish
      escaped = peer.messages.select { |m| m["type"] == "escaped" }
      assert_equal ["Concurrent::ScheduledTask"], escaped.map { |m| m["api"] }
      turned = peer.messages.index { |m| m["items"]&.any? { |i| i["id"] == "turned" } }
      assert_operator turned, :<, peer.messages.index(escaped.first), "the job runner's turns are its own"
    end
  end

  def test_an_autoload_is_left_for_the_application_to_load
    out = FakeDaemon.run("autoload :EventMachine, '/nowhere/em.rb'; puts 'ok'") { nil }
    assert_equal "ok\n", out
  end

  def test_a_real_clock_is_left_alone
    # How long a sleep really took, which it returns, is up to the machine.
    out = eval_with_probe("[Time.now.year > 2000, *[Time.method(:now), method(:sleep)].map { |m| m.source_location.to_s.include?('spul') }, sleep(0.001).class.name]", clock: "real")
    assert_equal [true, false, false, "Integer"], out
  end
end
