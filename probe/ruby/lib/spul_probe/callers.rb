# frozen_string_literal: true

require "rbconfig"

module SpulProbe
  # Who is asking for the time. A server, a connection pool or a job runner
  # measures its own waits against the monotonic clock while it blocks in
  # real time, and wakes up now and then to tidy. On a clock that stands
  # still those waits would never end, and each of its naps would look like
  # a timer the service is waiting for. So they keep real time, and the
  # application's code, and every other library's, reads the virtual clock.
  module Callers
    # Gems that wait on deadlines of their own, or nap in the background.
    REAL_TIME = %w[
      activerecord async concurrent-ruby connection_pool eventmachine excon good_job http httpx io-event
      listen net-http net-protocol pg puma rack-timeout redis-client resolv sidekiq solid_cable solid_cache
      solid_queue timeout
    ].to_h { |name| [name, true] }.freeze

    LIBRARY = "#{RbConfig::CONFIG["rubylibdir"]}/"
    # Of Ruby's own library, what measures the application's time.
    MEASURES = "#{LIBRARY}benchmark.rb"

    # What follows a gem's name: 7.1.0, 1.7.1-x86_64-linux, or a commit.
    VERSION = /-(?:\d[\w.]*(?:-[a-z][\w-]*)?|\h{7,})\z/

    @known = {}

    module_function

    # Whether the code in the file at `path` keeps real time.
    def real_time?(path)
      return false unless path

      known = @known[path]
      return known unless known.nil?

      # A copy, since another thread may be reading the last one.
      answer = library?(path)
      @known = @known.merge(path => answer) if @known.size < 10_000
      answer
    end

    def library?(path)
      return path != MEASURES if path.start_with?(LIBRARY)

      # .../gems/puma-7.1.0/lib/..., or, for a gem from git that holds
      # several, .../bundler/gems/rails-1a2b3c/activerecord/lib/...
      _, found, inside = path.rpartition("/gems/")
      return false if found.empty?

      gem, within = inside.split("/", 3)
      REAL_TIME.key?(gem.sub(VERSION, "")) || REAL_TIME.key?(within)
    end
  end
end
