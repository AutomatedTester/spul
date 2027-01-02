# frozen_string_literal: true

require "json"
require "open3"
require "rbconfig"
require "socket"
require "timeout"

# A daemon for one test: it welcomes the probes of a Ruby program and keeps
# what they send. The whole contract is checked by probe/conformance; the
# tests here are about what only a Ruby service does.
class FakeDaemon
  LIB = File.expand_path("../lib", __dir__)
  START = 946_684_800_000

  # One process's connection.
  class Peer
    attr_reader :messages

    def initialize(socket)
      @socket = socket
      @messages = []
      @lock = Mutex.new
      @more = ConditionVariable.new
      @commands = 0
      nil until @socket.gets == "\r\n"
      @socket.write("HTTP/1.1 101 Switching Protocols\r\n\r\n")
      @reader = Thread.new { read }
      @reader.report_on_exception = false
    end

    def send(message)
      text = message.to_json
      head = text.bytesize < 126 ? [0x81, text.bytesize].pack("CC") : [0x81, 126, text.bytesize].pack("CCn")
      @socket.write(head + text)
    end

    # The first message the block accepts, after the one given if one is,
    # waiting for it to arrive.
    def wait_for(what, after: nil)
      Timeout.timeout(10, nil, "no #{what} in #{messages}") do
        @lock.synchronize do
          from = after ? @messages.index { |m| m.equal?(after) } + 1 : 0
          loop do
            found = @messages.drop(from).find { |m| yield m }
            return found if found

            @more.wait(@lock)
          end
        end
      end
    end

    def wait_until_due(at)
      wait_for("timer due at #{at}") { |m| m["type"] == "work" && m["next_due_ms"] == START + at }
    end

    # Sends a command and returns its reply.
    def ask(type, **params)
      id = @commands += 1
      send({ type:, id:, **params })
      wait_for("reply to #{type}") { |m| m["type"] == "reply" && m["id"] == id }
    end

    def advance(to) = ask("clock.advance", to_ms: START + to)

    def pid = messages.first["pid"]

    def close = @socket.close

    # Waits until the process has closed the connection and all that it sent
    # is in `messages`.
    def wait_for_end
      Timeout.timeout(10, nil, "the connection is still open after #{messages}") { @reader.join }
    rescue IOError, SystemCallError
      nil # Closed by the test, or by a process that did not read all it was sent.
    end

    private

    def read
      while (head = @socket.read(2))
        length = head.getbyte(1) & 0x7F
        case length
        when 126 then length = @socket.read(2).unpack1("n")
        when 127 then length = @socket.read(8).unpack1("Q>")
        end
        key = @socket.read(4).unpack1("L")
        text = @socket.read(length).ljust(length + 3, "\0").unpack("L*").map { |word| word ^ key }.pack("L*")[0, length]
        break unless head.getbyte(0) == 0x81

        @lock.synchronize do
          @messages << JSON.parse(text)
          @more.broadcast
        end
      end
    end
  end

  # Runs `script`, or the Ruby program in `file`, with the probe loaded, and yields the daemon and the first
  # process's connection, once welcomed.
  def self.run(script, clock: "virtual", seed: 0, **program)
    daemon = new(clock:, seed:)
    daemon.start(script, **program)
    yield daemon, daemon.accept if block_given?
    daemon.finish
  rescue Timeout::Error => e
    raise e.class, "#{e.message}\nThe program printed: #{daemon.printed}"
  ensure
    daemon.stop
  end

  def initialize(clock:, seed:)
    @welcome = { type: "welcome", session: "s1", clock:, now_ms: START, seed:, periodic: [{ name: "sweep", every_ms: 1000 }] }
    @server = TCPServer.new("127.0.0.1", 0)
    @peers = []
  end

  def start(script, file: nil, flags: [], env: {}, args: [])
    env = {
      "RUBYLIB" => LIB, "RUBYOPT" => "-rspul_probe", "SPUL_PROBE_URL" => "ws://127.0.0.1:#{@server.addr[1]}/probe",
      "SPUL_PROBE_TOKEN" => "t", "SPUL_SERVICE" => "shop"
    }.merge(env)
    @stdin, @stdout, @process = Open3.popen2e(env, RbConfig.ruby, "-W", *flags, *(file || ["-e", "$stdout.sync = true\n#{script}"]), *args)
  end

  # The next process to connect, welcomed.
  def accept(now: START)
    peer = Timeout.timeout(10, nil, "no probe connected") { Peer.new(@server.accept) }
    peer.wait_for("hello") { |m| m["type"] == "hello" }
    peer.send(@welcome.merge(now_ms: now))
    @peers << peer
    peer
  end

  # Lets the program go on with no daemon to connect to.
  def refuse_more
    @server.close
    go_on
  end

  def printed = @stdout&.read_nonblock(10_000, exception: false)

  # Ends the program's `$stdin.gets`, which returns `line`.
  def go_on(line = "") = @stdin.puts(line)

  def line(seconds = 10) = Timeout.timeout(seconds) { @stdout.gets&.chomp }

  # The rest of what the program printed, once it has ended and all that its
  # probes sent has arrived. A program that has to outlive its last sleep, so
  # that its probe can answer, ends with `$stdin.read`.
  def finish
    @stdin.close
    Timeout.timeout(10) { @stdout.read }.tap { @peers.each(&:wait_for_end) }
  end

  # Asks the program, and so the processes it started, to end. Windows cannot
  # ask, and a program starts no others there: `stop` ends it.
  def end_politely
    return if Gem.win_platform?

    Process.kill(:TERM, @process.pid)
    @process.join(10)
  rescue Errno::ESRCH
    nil
  end

  def stop
    @server.close
    return unless @process

    Process.kill(:KILL, @process.pid) if @process.alive?
    @stdin.close
    @stdout.close
    # Windows deletes no file that it still has open.
    @process.join(10)
  rescue Errno::ESRCH
    nil
  end
end
