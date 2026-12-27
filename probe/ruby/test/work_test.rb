# frozen_string_literal: true

require "minitest/autorun"
require_relative "../lib/spul_probe/work"

class WorkTest < Minitest::Test
  class Stop < StandardError; end

  # Timeout, and a server that ends a slow request, raise in a thread from
  # outside it. One that comes while the work is being reported is raised as
  # soon as that is done.
  def test_a_thread_interrupted_as_its_work_begins_leaves_none_behind
    working = Thread.current
    ran = false
    work = SpulProbe::Work.new([]) do
      if work.items.any?
        Thread.handle_interrupt(Object => :never) { Thread.new { working.raise(Stop) }.join }
      end
    end
    assert_raises(Stop) { work.during("message", "query") { ran = true } }
    assert_empty work.items
    refute ran
  end

  # Ruby lets an interrupt in while it asks a class for its hash, as it does to
  # build `{ Object => :never }`.
  def test_a_thread_interrupted_as_its_work_ends_leaves_none_behind
    work = SpulProbe::Work.new([]) {}
    interrupt = TracePoint.new(:c_call) { |call| raise Stop if call.method_id == :hash }
    begin
      work.during("message", "query") { interrupt.enable(target_thread: Thread.current) }
    rescue Stop
      nil
    ensure
      interrupt.disable
    end
    assert_empty work.items
  end

  def test_an_interrupt_ends_what_the_work_does
    seen = []
    work = SpulProbe::Work.new([]) { seen << work.items.map { |i| i[:id] } }
    thread = Thread.new { work.during("message", "query") { sleep } }
    thread.report_on_exception = false
    Thread.pass while thread.status == "run"
    thread.raise(Stop)
    assert_raises(Stop) { thread.value }
    assert_equal [["query"], []], seen
  end
end
