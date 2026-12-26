# frozen_string_literal: true

require_relative "constants"
require_relative "wrapping"
require_relative "trace"
require_relative "work"

module SpulProbe
  # What the probe sees of the service's HTTP traffic: each request Puma
  # serves, and each call made through Net::HTTP, which most Ruby clients
  # use. Both are instrumented once loaded, if they are.
  module Http
    # One request: work, in its trace, until it is answered.
    class Served
      KEY = :spul_served

      def initialize(env)
        @trace = Trace.parse(env["HTTP_TRACEPARENT"])
        @method = env["REQUEST_METHOD"].to_s
        @path = path_of(env)
        @status = nil
      end

      def serve(&)
        Work.uninterrupted { received }
        Trace.in(@trace, &)
      ensure
        Work.uninterrupted do
          Thread.current[KEY] = nil
          answered
        end
      end

      # Puma is about to send this answer. A stream of events is answered
      # once it begins: it stays open for as long as the client likes.
      def answering(status, headers)
        @status = status.to_i
        type = headers.respond_to?(:find) && headers.find { |name, _| name.to_s.casecmp?("content-type") }
        answered if type && type.last.to_s.start_with?("text/event-stream")
      end

      private

      def received
        Thread.current[KEY] = self
        probe = Service.current
        @began = probe.now
        @finish = probe.work.add("request", "#{@method} #{@path}", trace_id: @trace&.trace_id)
        probe.record({ kind: "request", phase: "received", method: @method, path: @path }, @trace)
      end

      # A request whose connection the application took over, or whose client
      # went away, has no status, and is not recorded as answered.
      def answered
        finish, @finish = @finish, nil
        return unless finish

        if @status
          probe = Service.current
          probe.record({ kind: "request", phase: "answered", method: @method, path: @path,
                         status: @status.clamp(100, 599), duration_ms: [probe.now - @began, 0].max }, @trace)
        end
        finish.call
      end

      def path_of(env)
        path = env["REQUEST_URI"].to_s.sub(%r{\A\w+://[^/?]*}, "")
        path = "#{env["PATH_INFO"]}#{"?#{env["QUERY_STRING"]}" unless env["QUERY_STRING"].to_s.empty?}" if path.empty?
        path.start_with?("/") ? path : "/#{path}"
      end
    end

    # Puma::Server. What handle_request takes differs between its versions,
    # but one of them is the client.
    module Puma
      def handle_request(*args)
        client = args.find { |arg| arg.respond_to?(:env) }
        return super unless client&.env && Service.current&.connected?

        Served.new(client.env).serve { super }
      end

      def prepare_response(status, headers, *)
        Thread.current[Served::KEY]&.answering(status, headers)
        super
      end
    end

    # Net::HTTP: each call is a message until its answer has been read, and
    # carries the trace it is made in, unless it has one of its own.
    module Client
      def request(request, body = nil, &)
        # Not started, it starts and calls this again.
        return super unless started? && Service.current&.connected?

        trace = Trace.current
        ours = trace && !request.key?("traceparent")
        request["traceparent"] = trace.header if ours
        host = address.include?(":") ? "[#{address}]" : address
        url = "http#{"s" if use_ssl?}://#{host}:#{port}#{request.path}"
        Service.current.work.during("message", "#{request.method} #{url}", trace_id: trace&.trace_id) { super }
      ensure
        # The application may send the same request again, in another trace.
        request.delete("traceparent") if ours
      end
    end

    def self.install
      Constants.on("Puma::Server") { |server| server.prepend(Puma) }
      Constants.on("Net::HTTP") { |http| Wrapping.wrap(http, Client) }
    end
  end
end
