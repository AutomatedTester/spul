# frozen_string_literal: true

require "minitest/autorun"
require "net/http"
require_relative "fake_daemon"

# What probe/conformance does not check: how Puma and Net::HTTP are used.
class HttpTest < Minitest::Test
  TRACE = "00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01"
  ID = "a21624277586e6a45bcb144877366f07"

  # Serves the Rack application in `app`, and yields its port and the probe.
  def serving(app)
    script = <<~RUBY
      require "puma"
      require "puma/server"
      require "net/http"
      server = Puma::Server.new(#{app})
      puts server.add_tcp_listener("127.0.0.1", 0).addr[1]
      server.run.join
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      yield Integer(daemon.line), peer, daemon
      daemon.stop
      return
    end
  end

  def get(port, path, headers = { "traceparent" => TRACE })
    Net::HTTP.start("127.0.0.1", port) { |http| http.get(path, headers) }
  end

  def records(peer) = peer.messages.select { |m| m["type"] == "record" }

  def test_an_application_that_fails_answers_500
    serving("->(_env) { raise 'no' }") do |port, peer|
      assert_equal "500", get(port, "/a?b=c%20d").code
      answered = peer.wait_for("answer") { |m| m.dig("body", "phase") == "answered" }
      assert_equal [500, "/a?b=c%20d", ID], [answered["body"]["status"], answered["body"]["path"], answered["origin"]["trace_id"]]
    end
  end

  def test_a_stream_of_events_is_answered_once_it_begins
    app = <<~RUBY
      ->(_env) { [200, { "Content-Type" => "text/event-stream" }, Enumerator.new { |out| out << "data: 1\\n\\n"; $stdin.gets }] }
    RUBY
    serving(app) do |port, peer, daemon|
      reading = Thread.new { get(port, "/events").body }
      answered = peer.wait_for("answer") { |m| m.dig("body", "phase") == "answered" }
      assert_equal 200, answered["body"]["status"]
      peer.wait_for("idle", after: answered) { |m| m["items"] == [] }
      assert_predicate reading, :alive?
      daemon.go_on
      assert_equal "data: 1\n\n", reading.value
    end
  end

  def test_a_connection_the_application_takes_over_is_no_longer_work
    app = '->(env) { io = env["rack.hijack"].call; io.write("HTTP/1.1 101 Switching Protocols\r\n\r\n"); [-1, {}, []] }'
    serving(app) do |port, peer|
      socket = TCPSocket.new("127.0.0.1", port)
      socket.write("GET /cable HTTP/1.1\r\nHost: a\r\n\r\n")
      assert_equal "HTTP/1.1 101 Switching Protocols\r\n", socket.gets
      busy = peer.wait_for("work") { |m| m["type"] == "work" && m["items"].any? }
      peer.wait_for("idle", after: busy) { |m| m["items"] == [] }
      assert_equal ["received"], records(peer).map { |r| r["body"]["phase"] }
    ensure
      socket&.close
    end
  end

  def test_the_trace_follows_threads_and_ends_with_the_request
    echo = TCPServer.new("127.0.0.1", 0)
    seen = Queue.new
    Thread.new do
      loop do
        client = echo.accept
        seen << client.gets("\r\n\r\n")[/^traceparent: (.*)\r/i, 1]
        client.write("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
        client.close
      end
    end
    url = "http://127.0.0.1:#{echo.addr[1]}/x"
    app = <<~RUBY
      require("concurrent") && ($pool = Concurrent::FixedThreadPool.new(1)) && ($kept = Net::HTTP::Get.new("/x")) && lambda do |env|
        url = URI("#{url}")
        case env["PATH_INFO"]
        when "/pool"
          $pool.post { Net::HTTP.get(url) }
        when "/kept"
          Net::HTTP.start(url.host, url.port) { |http| http.request($kept) }
        when "/own"
          Net::HTTP.get(url, { "traceparent" => "mine" })
        else
          Thread.new { Net::HTTP.get(url) }.join
          $late ||= Thread.new { $stdin.gets; Net::HTTP.get(url) }
        end
        [200, {}, []]
      end
    RUBY
    serving(app) do |port, peer, daemon|
      get(port, "/")
      assert_equal TRACE, Timeout.timeout(5) { seen.pop }
      message = peer.wait_for("call") { |m| m["items"]&.any? { |i| i["kind"] == "message" } }
      assert_includes message["items"], { "kind" => "message", "id" => "GET #{url}", "trace_id" => ID }
      # A thread that a pool keeps is in the trace of each task it is given.
      other = TRACE.tr("a", "b")
      { TRACE => TRACE, other => other, "none" => nil }.each do |sent, expected|
        get(port, "/pool", { "traceparent" => sent })
        expected ? assert_equal(expected, Timeout.timeout(5) { seen.pop }) : assert_nil(Timeout.timeout(5) { seen.pop })
      end
      # The same request object, sent once in each trace.
      [TRACE, other].each do |sent|
        get(port, "/kept", { "traceparent" => sent })
        assert_equal sent, Timeout.timeout(5) { seen.pop }
      end
      get(port, "/own")
      assert_equal "mine", Timeout.timeout(5) { seen.pop }
      daemon.go_on
      assert_nil Timeout.timeout(5) { seen.pop }, "the request it began in is over"
    end
  ensure
    echo&.close
  end

  # As rack-mini-profiler and others do.
  def test_a_library_may_wrap_a_call_by_an_alias
    script = <<~RUBY
      require "net/http"
      class Net::HTTP
        alias_method :request_before, :request
        def request(...) = request_before(...)
      end
      server = TCPServer.new("127.0.0.1", 0)
      Thread.new do
        client = server.accept
        client.gets("\\r\\n\\r\\n")
        client.write("HTTP/1.1 200 OK\\r\\nContent-Length: 2\\r\\n\\r\\nok")
      end
      puts Net::HTTP.get(URI("http://127.0.0.1:\#{server.addr[1]}/x"))
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      assert_equal "ok", daemon.line
      call = peer.wait_for("call") { |m| m["items"]&.any? }
      assert_equal 1, call["items"].size
      peer.wait_for("idle", after: call) { |m| m["items"] == [] }
    end
  end

  def test_a_call_that_fails_is_over
    script = <<~RUBY
      require "net/http"
      server = TCPServer.new("127.0.0.1", 0)
      Thread.new { server.accept.tap { |client| client.gets("\\r\\n\\r\\n") }.close }
      begin
        Net::HTTP.start("127.0.0.1", server.addr[1], max_retries: 0) { |http| http.get("/x") }
      rescue EOFError
        puts "failed"
      end
      SpulProbe.declare("after").call
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      assert_equal "failed", daemon.line
      after = peer.wait_for("after") { |m| m["items"]&.any? { |i| i["id"] == "after" } }
      assert_equal 1, after["items"].size
    end
  end

  def test_reads_only_valid_traces
    require_relative "../lib/spul_probe/trace"
    trace = SpulProbe::Trace.parse(" #{TRACE.upcase} ")
    assert_equal [TRACE.upcase, ID, "fa0a615d3301a694"], [trace.header, trace.trace_id, trace.span_id]
    assert SpulProbe::Trace.parse(TRACE.sub(/\A00/, "01") + "-more")
    [nil, "", "x", "#{TRACE}-more", TRACE.sub(/\A00/, "ff"), "00-#{"0" * 32}-fa0a615d3301a694-01", "00-#{ID}-#{"0" * 16}-01"].each do |bad|
      assert_nil SpulProbe::Trace.parse(bad)
    end
  end
end
