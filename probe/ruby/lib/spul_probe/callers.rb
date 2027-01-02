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
      solid_queue sqlite3 timeout
    ].to_h { |name| [name, true] }.freeze

    LIBRARY = "#{RbConfig::CONFIG["rubylibdir"]}/"
    # Of Ruby's own library, what measures the application's time.
    MEASURES = "#{LIBRARY}benchmark.rb"

    # Gems that look for work, or tidy, over and over in the background.
    QUEUES = %w[good_job que sidekiq solid_cable solid_cache solid_queue].to_h { |name| [name, true] }.freeze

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

    # Whether the calling thread is one a queue library works in: its frames
    # are somewhere below.
    def queue?
      caller_locations(1).any? { |frame| frame.path && gems(frame.path).any? { |name| QUEUES.key?(name) } }
    end

    def library?(path)
      return path != MEASURES if path.start_with?(LIBRARY)

      gems(path).any? { |name| REAL_TIME.key?(name) }
    end

    # The names a file's gem may have.
    def gems(path)
      # .../gems/puma-7.1.0/lib/..., or, for a gem from git that holds
      # several, .../bundler/gems/rails-1a2b3c/activerecord/lib/...
      _, found, inside = path.rpartition("/gems/")
      return [] if found.empty?

      gem, within = inside.split("/", 3)
      [gem.sub(VERSION, ""), within]
    end
  end
end
