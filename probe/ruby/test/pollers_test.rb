# frozen_string_literal: true

require "minitest/autorun"
require "spul_probe/pollers"

class PollersTest < Minitest::Test
  # As Solid Queue's: `naps` are how long it was told to wait each time.
  class Poller
    attr_reader :naps, :woken

    def initialize(every, looks: 1)
      @every = every
      @looks = looks
      @naps = []
      @woken = 0
    end

    def polling_interval = @every
    def wake_up = @woken += 1
    def run = start_loop { yield if block_given? }

    private

    def start_loop
      @looks.times { interruptible_sleep(polling_interval) }
      yield
    end

    def interruptible_sleep(time) = @naps << time

    prepend SpulProbe::Pollers::Poller
  end

  def setup = SpulProbe::Pollers.after_fork
  def teardown = SpulProbe::Pollers.after_fork

  def test_a_poller_keeps_its_own_pace_until_the_clock_moves
    poller = Poller.new(1)
    poller.run
    assert_equal [1], poller.naps
  end

  def test_the_clocks_move_wakes_what_polls_and_nothing_that_has_stopped
    poller = Poller.new(1)
    poller.run { SpulProbe::Pollers.look }
    SpulProbe::Pollers.look
    assert_equal 1, poller.woken
  end

  def test_a_poller_that_cannot_be_woken_keeps_none_from_waking
    broken = Poller.new(1)
    def broken.wake_up = raise(IOError, "closed stream")
    poller = Poller.new(1)
    broken.run { poller.run { SpulProbe::Pollers.look } }
    assert_equal 1, poller.woken
  end

  def test_a_poller_looks_often_for_a_while_after_the_clocks_move
    now = 100.0
    SpulProbe::Pollers.look(now)
    pollers = SpulProbe::Pollers
    assert_equal pollers::OFTEN_S, pollers.nap(1, 1, now + 0.1)
    assert_equal 0, pollers.nap(0, 1, now + 0.1)
    assert_equal 1, pollers.nap(1, 1, now + pollers::A_WHILE_S)
  end

  def test_a_worker_with_no_room_waits_for_room
    # Longer than its interval: it is woken once a job of its own has ended.
    SpulProbe::Pollers.look(100.0)
    assert_equal 600, SpulProbe::Pollers.nap(600, 1, 100.1)
  end
end
