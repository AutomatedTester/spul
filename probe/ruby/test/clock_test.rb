# frozen_string_literal: true

require "minitest/autorun"
require "timeout"
require_relative "../lib/spul_probe/clock"

# The virtual clock on its own, not installed.
class ClockTest < Minitest::Test
  START = 946_684_800_000

  def setup
    @clock = SpulProbe::Clock.new(START)
    @seen = Queue.new
  end

  # Starts a thread and waits until `count` threads sleep on the clock.
  def asleep(count = 1, &block)
    thread = Thread.new(&block)
    thread.report_on_exception = false
    Timeout.timeout(5) { Thread.pass until @clock.state[:pending] == count }
    thread
  end

  def seen = Array.new(@seen.size) { @seen.pop }

  def test_a_sleep_waits_for_the_clock
    thread = asleep { @clock.sleep(1.5) }
    assert_equal({ now_ms: START, fired: 0, pending: 1, next_due_ms: START + 1500 }, @clock.state)
    assert_equal({ now_ms: START + 1000, fired: 0, pending: 1, next_due_ms: START + 1500 }, @clock.advance(START + 1000))
    assert_equal({ now_ms: START + 2000, fired: 1, pending: 0, next_due_ms: nil }, @clock.advance(START + 2000))
    assert thread.join(5)
  end

  def test_sleepers_wake_in_due_order_each_at_its_time
    asleep(1) { @clock.sleep(2); @seen << [:b, @clock.now - START] }
    asleep(2) { @clock.sleep(1); @seen << [:a, @clock.now - START] }
    asleep(3) { @clock.sleep(2); @seen << [:c, @clock.now - START] }
    assert_equal 3, @clock.advance(START + 5000)[:fired]
    assert_equal [[:a, 1000], [:b, 2000], [:c, 2000]], seen
  end

  def test_a_loop_turns_once_for_every_sleep_the_clock_passes
    asleep { loop { @clock.sleep(1); @seen << (@clock.now - START) } }
    assert_equal({ now_ms: START + 3500, fired: 3, pending: 1, next_due_ms: START + 4000 }, @clock.advance(START + 3500))
    assert_equal [1000, 2000, 3000], seen
  end

  def test_a_thread_that_waits_for_something_else_does_not_hold_the_clock
    gate = Queue.new
    thread = asleep { @clock.sleep(1); gate.pop }
    Timeout.timeout(5) { assert_equal 1, @clock.advance(START + 5000)[:fired] }
    gate << true
    assert thread.join(5)
  end

  def test_a_thread_that_gets_on_with_short_waits_keeps_the_clock_at_its_time
    # Long enough that a busy machine does not reach it between two steps.
    @clock = SpulProbe::Clock.new(START, blocked_s: 2)
    asleep do
      @clock.sleep(1)
      8.times do
        SpulProbe::Clock::REAL_SLEEP.bind_call(self, 0.3)
        @clock.progress
      end
      @seen << (@clock.now - START)
    end
    @clock.advance(START + 5000)
    assert_equal [1000], seen
  end

  def test_an_alarm_rings_in_its_turn
    asleep { @clock.sleep(2); @seen << [:sleeper, @clock.now - START] }
    @clock.at(START + 1000) { @seen << [:alarm, @clock.now - START] }
    @clock.at(START + 3000) { @seen << [:late, @clock.now - START] }
    off = @clock.at(START + 1500) { @seen << [:off, 0] }
    @clock.forget(off)
    # The daemon was told of its time, so it is no timer of the service's.
    assert_equal START + 2000, @clock.next_due
    assert_equal({ now_ms: START + 2500, fired: 1, pending: 0, next_due_ms: nil }, @clock.advance(START + 2500))
    assert_equal [[:alarm, 1000], [:sleeper, 2000]], seen
  end

  def test_the_shortest_sleep_moves_the_clock
    asleep { loop { @clock.sleep(1e-9) } }
    assert_equal 2, @clock.advance(START + 0.11)[:fired]
  end

  def test_the_clock_does_not_go_back
    @clock.advance(START + 10)
    assert_raises(ArgumentError) { @clock.advance(START + 9) }
    assert_raises(ArgumentError) { @clock.advance(nil) }
    assert_raises(ArgumentError) { @clock.advance(Float::INFINITY) }
    assert_equal START + 10, @clock.advance(START + 10)[:now_ms]
  end

  def test_a_timeout_ends_a_sleep
    thread = asleep { Timeout.timeout(0.05) { @clock.sleep(60) } }
    assert_raises(Timeout::Error) { thread.join(5) }
    assert_equal 0, @clock.state[:pending]
  end

  def test_rousing_or_killing_a_thread_ends_its_sleep
    thread = asleep { @clock.sleep(60); :woken }
    @clock.rouse(thread)
    assert_equal :woken, thread.value
    asleep { @clock.sleep(60) }.kill.join(5)
    assert_equal 0, @clock.state[:pending]
  end

  def test_released_the_clock_runs_on_and_sleepers_sleep_the_rest
    @clock.advance(START + 1000)
    thread = asleep { @clock.sleep(0.05) }
    @clock.release
    assert thread.join(5)
    assert_operator @clock.now, :>=, START + 1050
    @clock.sleep(0.001)
    assert_raises(RuntimeError) { @clock.advance(START + 60_000) }
  end

  def test_says_when_what_is_due_changes
    changes = 0
    @clock = SpulProbe::Clock.new(START) { changes += 1 }
    asleep { @clock.sleep(1) }
    Timeout.timeout(5) { Thread.pass until changes == 1 }
    @clock.advance(START + 1000)
    assert_equal 3, changes, "asleep, woken, and the clock at its new time"
  end
end
