# frozen_string_literal: true

# Not a gem. All of it, and not only its extension: Bootsnap would then take
# the application's own `require "socket"` for done.
require "socket"

module SpulProbe
  # Just enough of a WebSocket client for the probe's one connection to the
  # daemon: text frames, ping and close, over ws://.
  #
  # Sending is safe from any thread. Reading happens on one thread: the
  # handshake's, then the probe's reader thread.
  class Connection
    class Closed < StandardError; end

    URL = %r{\Aws://(?:\[(?<v6>[^\]]+)\]|(?<host>[^:/?]+))(?::(?<port>\d+))?(?<path>/[^#]*|\?[^#]*)?\z}

    # The runtime's own, before the probe seeds it.
    RANDOM_BYTES = Random.method(:urandom).unbind

    # Opens a WebSocket to `url` within `timeout` seconds.
    def self.open(url, timeout)
      parts = URL.match(url) or raise Closed, "not a ws:// URL: #{url}"
      host = parts[:v6] || parts[:host]
      port = (parts[:port] || 80).to_i
      socket = TCPSocket.new(host, port, connect_timeout: timeout)
      connection = new(socket, timeout)
      connection.shake_hands("#{parts[:v6] ? "[#{host}]" : host}:#{port}", parts[:path])
      connection
    rescue StandardError
      socket&.close
      raise
    end

    attr_accessor :timeout
    attr_reader :reason

    def initialize(socket, timeout)
      @socket = socket
      @socket.binmode
      @socket.sync = true
      # Not Nagle's: each message matters now, not once the last is acknowledged.
      @socket.setsockopt(Socket::IPPROTO_TCP, Socket::TCP_NODELAY, 1)
      @timeout = timeout
      @buffer = "".b
      @sending = Mutex.new
      @reason = nil
    end

    def closed? = !@reason.nil?

    def shake_hands(host, path)
      path = "/#{path}" unless path&.start_with?("/")
      key = [random(16)].pack("m0")
      @socket.write("GET #{path} HTTP/1.1\r\nHost: #{host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n" \
                    "Sec-WebSocket-Key: #{key}\r\nSec-WebSocket-Version: 13\r\n\r\n")
      fill until (ended = @buffer.index("\r\n\r\n"))
      head = @buffer.slice!(0, ended + 4)
      return if head.start_with?("HTTP/1.1 101")

      raise Closed, "the daemon refused the probe: #{head.lines.first&.strip}"
    end

    # Sends a text message, or does nothing once the connection has closed.
    # Whatever stops the calling thread (Timeout.timeout, Thread#kill) waits
    # until the frame is out: half a frame would break the connection.
    def send(text)
      data = frame(0x1, text.b)
      Thread.handle_interrupt(Object => :never) do
        @sending.synchronize { write(data) }
      end
    end

    # The next text message. Raises Closed once the connection has closed.
    def receive
      message = nil
      loop do
        final, opcode, payload = read_frame
        case opcode
        when 0x8
          @sending.synchronize { write(frame(0x8, payload[0, 2])) }
          finish(payload.length > 2 ? payload[2..].force_encoding(Encoding::UTF_8).scrub : "closed by the daemon")
          raise Closed, reason
        when 0x9
          @sending.synchronize { write(frame(0xA, payload)) }
          next
        when 0x1 then message = payload
        when 0x0 then message&.<<(payload)
        else next # A pong, or binary, which the daemon does not send.
        end
        return message.force_encoding(Encoding::UTF_8) if final && message
      end
    end

    # Closes the connection, without a close frame.
    def drop(why)
      finish(why)
    end

    # Closes a forked child's copy of the socket, which its parent still uses.
    def leave
      @reason = "forked"
      @socket.close
    end

    private

    def write(data)
      return if closed?

      @socket.write(data)
    rescue IOError, SystemCallError => e
      finish(e.message)
    end

    def finish(why)
      return if closed?

      @reason = why
      # Ends a write that another thread is in. Closing the socket under it
      # would raise an error in that thread, which is the application's.
      begin
        @socket.shutdown
      rescue IOError, SystemCallError
        nil # The daemon has gone already.
      end
      @sending.owned? ? @socket.close : @sending.synchronize { @socket.close }
    end

    def read_frame
      first, second = read(2).unpack("CC")
      length = second & 0x7F
      case length
      when 126 then length = read(2).unpack1("n")
      when 127 then length = read(8).unpack1("Q>")
      end
      key = read(4) if second.anybits?(0x80)
      payload = read(length)
      [first.anybits?(0x80), first & 0x0F, key ? mask(payload, key) : payload]
    end

    def read(count)
      fill while @buffer.bytesize < count
      @buffer.slice!(0, count)
    end

    def fill
      raise Closed, "the daemon did not answer within #{@timeout} s" if @timeout && !@socket.wait_readable(@timeout)

      @buffer << @socket.readpartial(65_536)
    rescue IOError, SystemCallError => e
      finish(e.message)
      raise Closed, reason
    end

    # A client's frame: always masked, always final.
    def frame(opcode, payload)
      length = payload.bytesize
      head =
        if length < 126 then [0x80 | opcode, 0x80 | length].pack("CC")
        elsif length < 65_536 then [0x80 | opcode, 0x80 | 126, length].pack("CCn")
        else [0x80 | opcode, 0x80 | 127, length].pack("CCQ>")
        end
      key = random(4)
      head << key << mask(payload, key)
    end

    def mask(payload, key)
      words = payload.bytesize.fdiv(4).ceil
      repeated = key.unpack1("L")
      padded = payload.ljust(words * 4, "\0".b)
      padded.unpack("L*").map! { |word| word ^ repeated }.pack("L*").byteslice(0, payload.bytesize)
    end

    def random(count) = RANDOM_BYTES.bind_call(Random, count)
  end
end
