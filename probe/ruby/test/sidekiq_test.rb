# frozen_string_literal: true

require "minitest/autorun"
require_relative "fake_daemon"

# What needs no Redis. The jobs themselves are checked by probe/conformance.
class SidekiqTest < Minitest::Test
  def test_how_often_sidekiq_looks_does_not_change_what_the_jobs_draw
    drawn = [0, 7].map do |looks|
      # Libraries may warn first.
      printed = FakeDaemon.run(<<~RUBY) { nil }
        require "sidekiq"
        require "sidekiq/fetch"
        require "sidekiq/scheduled"
        config = Sidekiq::Config.new
        config[:poll_interval_average] = 5
        config.queues = %w[mail,3 default,1]
        fetch = Sidekiq::BasicFetch.new(config.default_capsule)
        poller = Sidekiq::Scheduled::Poller.allocate
        #{looks}.times { fetch.queues_cmd; poller.send(:rand) }
        puts rand
      RUBY
      printed.lines.last
    end
    assert_match(/\A0\.\d+\n\z/, drawn.first)
    assert_equal 1, drawn.uniq.size
  end
end
