# frozen_string_literal: true

require_relative "constants"

module SpulProbe
  # The trace a request came with, kept while it is served. Fiber storage
  # holds it, so the threads and fibers the request starts have it too.
  class Trace
    HEADER = /\A(\h{2})-(\h{32})-(\h{16})-\h{2}(-.*)?\z/
    KEY = :spul_trace

    attr_reader :header, :trace_id, :span_id
    attr_accessor :over

    # Reads a traceparent header, or returns nil when it is not a valid one.
    def self.parse(value)
      header = value.to_s.strip
      version, trace_id, span_id, more = HEADER.match(header.downcase)&.captures
      return if version.nil? || version == "ff" || (version == "00" && more)
      return if trace_id.delete("0").empty? || span_id.delete("0").empty?

      new(header, trace_id, span_id)
    end

    # The trace of what the calling thread is doing, or nil.
    def self.current
      trace = Fiber[KEY]
      trace unless trace.nil? || trace.over
    end

    # Runs the block in `trace`, or in none. A pool may have started a thread
    # meanwhile that outlives the block: the trace is over for it then.
    def self.in(trace)
      before = Fiber[KEY]
      trace &&= new(trace.header, trace.trace_id, trace.span_id)
      # An interrupt before here has nothing to put back.
      begin
        Fiber[KEY] = trace
        yield
      ensure
        Fiber[KEY] = before
        trace&.over = true
      end
    end

    # Concurrent Ruby's thread pools, which Rails uses too: a task runs in the
    # trace it was given to the pool in, whatever its thread did before.
    module Pool
      def post(*args, &task)
        return super unless task

        trace = Trace.current
        super(*args) { |*given| Trace.in(trace) { task.call(*given) } }
      end
    end

    def self.install
      Constants.on("Concurrent::RubyExecutorService") { |pool| pool.prepend(Pool) }
    end

    def initialize(header, trace_id, span_id)
      @header = header
      @trace_id = trace_id
      @span_id = span_id
      @over = false
    end
  end
end
