# frozen_string_literal: true

require_relative "active_job"
require_relative "clock"
require_relative "connection"
require_relative "http"
require_relative "jobs"
require_relative "json"
require_relative "outside"
require_relative "pollers"
require_relative "postgres"
require_relative "seeded_random"
require_relative "sidekiq"
require_relative "sqlite"
require_relative "virtual_time"
require_relative "work"

module SpulProbe
  # The probe in one process: its connection to the daemon, the work it
  # reports, what it records and the commands it answers.
  class Service
    NAME = "spul-probe-ruby 0.1.0"
    # The first Ruby the probe supports.
    OLDEST_RUBY = [3, 3].freeze
    # How long the probe waits for the daemon before letting the service
    # run without it.
    CONNECT_TIMEOUT_S = 10.0

    class Refused < StandardError; end

    module Fork
      def _fork
        nth = Service.count_fork
        pid = super
        Service.after_fork(nth) if pid.zero?
        pid
      end

      # Forks without calling _fork, and goes on in the child.
      def daemon(...)
        nth = Service.count_fork
        super.tap { Service.after_fork(nth) }
      end
    end

    @forks = 0

    class << self
      # The probe in this process, once connected.
      attr_reader :current

      # Connects and installs the probe. Leaves the service unchanged when
      # the variables are missing or the daemon does not welcome the probe.
      def start(env = ENV)
        return unless env["SPUL_PROBE_URL"] && env["SPUL_PROBE_TOKEN"] && env["SPUL_SERVICE"]
        if (RUBY_VERSION.split(".").first(2).map(&:to_i) <=> OLDEST_RUBY).negative?
          return warn("spul: the service probe needs Ruby #{OLDEST_RUBY.join(".")} or later, and this is #{RUBY_VERSION}")
        end

        probe = connect(env) or return
        install(probe)
        @current = probe
        probe.run
      rescue StandardError => e
        # Never stops the service from starting.
        warn("spul: the service probe did not start: #{e.message}")
      end

      def count_fork = @forks += 1

      # A process forked after its parent connected connects on its own, and
      # keeps the clock its parent installed.
      def after_fork(nth)
        parent = @current or return
        # On a thread of its own, since a signal handler, which may take no
        # lock, can fork too.
        Thread.new { take_over(parent, nth) }.join
      end

      private

      def take_over(parent, nth)
        @forks = 0
        parent.connection.leave
        parent.clock&.after_fork
        Pollers.after_fork
        SeededRandom.after_fork(nth) if parent.clock
        @current = nil
        probe = connect(ENV, clock: parent.clock, escaped: parent.escapes)
        if probe
          @current = probe
          probe.run
        else
          parent.clock&.release
        end
      rescue StandardError => e
        parent&.clock&.release
        warn("spul: the service probe did not start in a forked process: #{e.message}")
      end

      def connect(env, **inherited)
        connection = Connection.open(env["SPUL_PROBE_URL"], CONNECT_TIMEOUT_S)
        connection.send(Json.generate(
                          type: "hello", protocol: 1, service: env["SPUL_SERVICE"],
                          runtime_version: "ruby #{RUBY_VERSION}", pid: Process.pid,
                          token: env["SPUL_PROBE_TOKEN"], probe: NAME
                        ))
        welcome = check(Json.parse(connection.receive))
        connection.timeout = nil
        new(connection, welcome, env["SPUL_SERVICE"], **inherited)
      rescue Refused, Json::ParseError, Connection::Closed, IOError, SystemCallError, SocketError
        connection&.drop("not welcomed")
        nil
      end

      def check(welcome)
        good = welcome.is_a?(Hash) && welcome["type"] == "welcome" &&
               %w[virtual real].include?(welcome["clock"]) &&
               welcome["now_ms"].is_a?(Numeric) && welcome["seed"].is_a?(Integer) &&
               welcome["periodic"].is_a?(Array) && welcome["periodic"].all? { |p| p.is_a?(Hash) && p["name"].is_a?(String) }
        raise Refused unless good

        welcome
      end

      def install(probe)
        if probe.clock
          VirtualTime.install(probe.clock) { |api, detail| current&.escaped(api, detail) }
          SeededRandom.install(probe.seed, probe.service)
        end
        ActiveJob.install
        Pollers.install if probe.clock
        Sidekiq.install(probe.clock)
        Http.install
        Outside.install
        Postgres.install
        Sqlite.install
        Trace.install
        Process.singleton_class.prepend(Fork)
      end
    end

    attr_reader :connection, :service, :clock, :work, :jobs, :seed, :escapes

    def initialize(connection, welcome, service, clock: nil, escaped: {})
      @connection = connection
      @service = service
      @seed = welcome["seed"]
      @escapes = escaped.dup
      @flushing = Mutex.new
      @last = nil
      @work = Work.new(welcome["periodic"].map { |p| p["name"] }) { changed }
      @jobs = Jobs.new(self)
      return unless welcome["clock"] == "virtual"

      @clock = clock || Clock.new(welcome["now_ms"]) { Service.current&.flush }
      @clock.catch_up(welcome["now_ms"])
    end

    def connected? = !@connection.closed?

    # Reports the work, then answers commands on a thread of its own.
    def run
      flush
      serving = Queue.new
      @reader = Thread.new { serve(serving) }
      @reader.name = "spul-probe"
      @reader.report_on_exception = false
      # Puma warns of threads a fork would lose; this one starts again there.
      @reader.thread_variable_set(:fork_safe, true)
      serving.pop
      self
    end

    # Sends the work when it has changed since it was last sent.
    def flush
      Thread.handle_interrupt(Object => :never) do
        @flushing.synchronize do
          message = { type: "work", items: @work.items, next_due_ms: @clock&.next_due }
          next if message == @last

          @last = message
          send(message)
        end
      end
    end

    # Records something the service did, in the trace it did it in.
    def record(body, trace)
      origin = { process: "service:#{@service}" }
      origin.update(trace_id: trace.trace_id, span_id: trace.span_id) if trace
      send({ type: "record", origin:, body: })
    end

    # Milliseconds, to measure a duration with.
    def now = @clock ? @clock.now : Clock.real_monotonic * 1000.0

    # Milliseconds since 1970.
    def wall = @clock ? @clock.now : Clock::REAL_CLOCK.bind_call(Process, Process::CLOCK_REALTIME, :float_millisecond)

    # Reports, once, something the clock could not take over.
    def escaped(api, detail)
      return if @escapes[api]

      @escapes[api] = true
      send({ type: "escaped", api:, detail: })
    end

    # Reports a connection to another machine that the probe refused.
    def blocked(host, port) = send({ type: "blocked", host:, port: })

    private

    def changed
      @clock&.progress
      flush
    end

    def send(message)
      @connection.send(Json.generate(message))
    end

    def serve(serving)
      serving << true
      loop { answer(@connection.receive) }
    rescue Connection::Closed
      nil
    ensure
      # Nothing else would answer, or move the clock, now.
      @connection.drop("the probe stopped")
      @clock&.release
    end

    def answer(text)
      command = Json.parse(text)
      id = command["id"] if command.is_a?(Hash)
      return unless id.is_a?(Integer)

      result = perform(command)
      # The work the clock's move changed reaches the daemon first.
      flush
      send({ type: "reply", id:, result: })
    rescue Json::ParseError
      nil # Nothing says which command it was.
    rescue StandardError => e
      send({ type: "reply", id:, error: e.message.empty? ? e.class.name : e.message })
    end

    def perform(command)
      case command["type"]
      when "clock.advance"
        raise "the clock is real: there is nothing to advance" unless @clock

        @clock.advance(command["to_ms"]).tap { Pollers.look }
      when "clock.now"
        @clock ? @clock.state : { now_ms: wall, fired: 0, pending: 0, next_due_ms: nil }
      else raise "the Ruby probe has no command #{command["type"]}"
      end
    end
  end
end
