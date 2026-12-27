# frozen_string_literal: true

require "minitest/autorun"
require_relative "../lib/spul_probe/callers"

class CallersTest < Minitest::Test
  def real?(path) = SpulProbe::Callers.real_time?(path)

  def test_servers_pools_and_job_runners_keep_real_time
    assert real?("/usr/lib/ruby/gems/3.3.0/gems/puma-7.1.0/lib/puma/reactor.rb")
    assert real?("/app/vendor/bundle/ruby/3.3.0/gems/concurrent-ruby-1.3.5/lib/concurrent-ruby/concurrent/timer.rb")
    assert real?("/usr/lib/ruby/gems/3.3.0/gems/pg-1.6.2-x86_64-linux/lib/pg/connection.rb")
    assert real?("/usr/lib/ruby/gems/3.3.0/gems/redis-client-0.26.1/lib/redis_client.rb")
    assert real?("/app/vendor/bundle/ruby/3.3.0/bundler/gems/rails-0a1b2c3d4e5f/activerecord/lib/active_record.rb")
    assert real?("/app/vendor/bundle/ruby/3.3.0/bundler/gems/redis-client-0a1b2c3d4e5f/lib/redis_client.rb")
  end

  def test_so_does_rubys_own_library_but_not_what_measures_the_application
    lib = RbConfig::CONFIG["rubylibdir"]
    assert real?("#{lib}/timeout.rb")
    refute real?("#{lib}/benchmark.rb")
  end

  def test_the_application_and_its_other_gems_read_the_clock
    refute real?("/app/lib/puma.rb")
    refute real?("/app/puma-7.1.0/x.rb")
    refute real?("/usr/lib/ruby/gems/3.3.0/gems/retriable-3.1.2/lib/retriable.rb")
    refute real?("/usr/lib/ruby/gems/3.3.0/gems/puma-plugin-extra-1.0/lib/x.rb")
    refute real?("/app/vendor/bundle/ruby/3.3.0/bundler/gems/rails-0a1b2c3d4e5f/activesupport/lib/active_support.rb")
    refute real?("-e")
    refute real?(nil)
  end
end
