# frozen_string_literal: true

require_relative "callers"
require_relative "clock"
require_relative "constants"

module SpulProbe
  # Puts a Clock in place of the runtime's: Time.now, Time.new without
  # arguments, Process.clock_gettime, sleep, Date.today and DateTime.now.
  #
  # The core methods are redefined, not prepended to, so that what replaces
  # them later still can: ActiveSupport's travel_to and Timecop redefine the
  # same methods.
  module VirtualTime
    MAIN = Ractor.current
    REAL_AT = Time.method(:at).unbind
    # Who defines Time's initialize: a subclass may have one of its own.
    INITIALIZER = Time.instance_method(:initialize).owner

    CLOCKS = %i[
      CLOCK_MONOTONIC CLOCK_MONOTONIC_RAW CLOCK_MONOTONIC_COARSE CLOCK_BOOTTIME CLOCK_UPTIME_RAW
      CLOCK_MONOTONIC_RAW_APPROX CLOCK_UPTIME_RAW_APPROX
    ].filter_map { |name| Process.const_get(name) if Process.const_defined?(name) }.to_h { |id| [id, :monotonic] }
    CLOCKS[Process::CLOCK_REALTIME] = :wall
    CLOCKS[Process::CLOCK_REALTIME_COARSE] = :wall if Process.const_defined?(:CLOCK_REALTIME_COARSE)
    CLOCKS.freeze

    # Nanoseconds to each unit Process.clock_gettime takes.
    UNITS = {
      nanosecond: ->(ns) { ns },
      microsecond: ->(ns) { ns / 1_000 },
      millisecond: ->(ns) { ns / 1_000_000 },
      second: ->(ns) { ns / 1_000_000_000 },
      float_microsecond: ->(ns) { ns / 1_000.0 },
      float_millisecond: ->(ns) { ns / 1_000_000.0 },
      float_second: ->(ns) { ns / 1_000_000_000.0 },
    }.freeze

    module Today
      def today(start = Date::ITALY)
        now = Time.now
        civil(now.year, now.month, now.day, start)
      end
    end

    module Now
      def now(start = Date::ITALY)
        now = Time.now
        civil(now.year, now.month, now.day, now.hour, now.min, now.sec + now.subsec,
              Rational(now.utc_offset, 86_400), start)
      end
    end

    # Thread#wakeup and Thread#run end a sleep on the clock too.
    module Rousing
      def wakeup
        VirtualTime.clock.rouse(self)
        super
      end

      def run
        VirtualTime.clock.rouse(self)
        super
      end
    end

    module Escaping
      def initialize(...)
        VirtualTime.scheduled(self.class)
        super
      end
    end

    module Parallel
      def new(...)
        VirtualTime.escaped("Ractor", "code in a Ractor reads real time and random numbers")
        super
      end
    end

    class << self
      attr_reader :clock

      def install(clock, &escaped)
        @clock = clock
        @escaped = escaped
        verbose, $VERBOSE = $VERBOSE, nil
        install_time
        install_process
        install_sleep
        Thread.prepend(Rousing)
        Constants.on("Date") { |date| date.singleton_class.prepend(Today) }
        Constants.on("DateTime") { |datetime| datetime.singleton_class.prepend(Now) }
        report_escapes
      ensure
        $VERBOSE = verbose
      end

      # The clock's time as a `time_class`, in the zone given as `in:`.
      def time(time_class, **zone)
        ns = nanoseconds(@clock.now)
        REAL_AT.bind_call(time_class, ns / 1_000_000_000, ns % 1_000_000_000, :nsec, **zone)
      end

      # A float holds milliseconds since 1970 well enough, but not nanoseconds.
      def nanoseconds(ms)
        whole = ms.floor
        (whole * 1_000_000) + ((ms - whole) * 1_000_000).round
      end

      def escaped(api, detail) = @escaped.call(api, detail)

      def read(id, unit, path)
        kind = CLOCKS[id]
        convert = UNITS[unit || :float_second]
        if kind.nil? || convert.nil? || (kind == :monotonic && Callers.real_time?(path))
          return Clock::REAL_CLOCK.bind_call(Process, id, unit)
        end

        convert.call(nanoseconds(kind == :wall ? @clock.now : @clock.elapsed))
      end

      def sleep(receiver, args, path)
        seconds = args.first
        # Forever, now, not a time at all, and naps that are not the
        # application's.
        unless args.size == 1 && seconds.respond_to?(:divmod) && seconds.positive? && !Callers.real_time?(path)
          return Clock::REAL_SLEEP.bind_call(receiver, *args)
        end

        began = @clock.now
        begin
          @clock.sleep(seconds.to_f)
        rescue ThreadError
          # A signal handler may not take the clock's lock.
          Clock::REAL_SLEEP.bind_call(receiver, seconds)
        end
        ((@clock.now - began) / 1000.0).round
      end

      # Reports a timer of concurrent-ruby's that the application, or a
      # library that acts for it, has set.
      def scheduled(timer)
        between = %r{\A<internal:|\A#{Regexp.escape(__dir__)}/|/concurrent-ruby-}
        setter = caller_locations(2).find { |frame| !frame.path&.match?(between) }
        # None when a TimerTask sets its own next turn, long after it was made.
        return if setter.nil? || Callers.real_time?(setter.path)

        escaped(timer.name, "runs on real time")
      end

      private

      # Each is a `def`, which a Ractor may call, as it may not what a block
      # defines. In a Ractor of the application's own they stay the runtime's.
      def install_time
        Time.singleton_class.class_eval do
          alias_method :spul_real_now, :now
          alias_method :spul_real_new, :new

          def now(**zone)
            Ractor.current.equal?(MAIN) ? VirtualTime.time(self, **zone) : spul_real_now(**zone)
          end

          def new(*args, **options, &block)
            if args.empty? && (options.empty? || options.keys == [:in]) &&
               instance_method(:initialize).owner.equal?(INITIALIZER) && Ractor.current.equal?(MAIN)
              VirtualTime.time(self, **options)
            else
              spul_real_new(*args, **options, &block)
            end
          end
        end
      end

      def install_process
        Process.singleton_class.class_eval do
          alias_method :spul_real_clock_gettime, :clock_gettime

          def clock_gettime(id, unit = :float_second)
            return spul_real_clock_gettime(id, unit) unless Ractor.current.equal?(MAIN)

            VirtualTime.read(id, unit, caller_locations(1, 1)&.first&.path)
          end
        end
      end

      def install_sleep
        [Kernel, Kernel.singleton_class].each do |owner|
          owner.class_eval do
            alias_method :spul_real_sleep, :sleep

            def sleep(*args)
              return spul_real_sleep(*args) unless Ractor.current.equal?(MAIN)

              VirtualTime.sleep(self, args, caller_locations(1, 1)&.first&.path)
            end
          end
        end
        Kernel.send(:private, :sleep, :spul_real_sleep)
      end

      def report_escapes
        Constants.on("EventMachine") { escaped("EventMachine", "its timers run on real time") }
        Ractor.singleton_class.prepend(Parallel)
        Constants.on("Concurrent::ScheduledTask") { |task| task.prepend(Escaping) }
        Constants.on("Concurrent::TimerTask") { |task| task.prepend(Escaping) }
      end
    end
  end
end
