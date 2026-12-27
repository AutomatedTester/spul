# frozen_string_literal: true

require "minitest/autorun"
require "socket"
require "timeout"
require_relative "../lib/spul_probe/connection"

class ConnectionTest < Minitest::Test
  Connection = SpulProbe::Connection

  # No test may wait for ever on the other end.
  def run = Timeout.timeout(15) { super }

  # Connects, and yields the connection and the server's end of it.
  def connected(path: "/probe", timeout: 5)
    server = TCPServer.new("127.0.0.1", 0)
    server.setsockopt(:SOCKET, :RCVBUF, 4096)
    opening = Thread.new { Connection.open("ws://127.0.0.1:#{server.addr[1]}#{path}", timeout) }
    opening.report_on_exception = false
    peer = server.accept
    head = peer.gets("\r\n\r\n")
    peer.write("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n")
    yield opening.value, peer, head
  ensure
    [peer, server].compact.each(&:close)
  end

  # The opcode and payload of a client's frame.
  def frame_from(peer)
    first, second = peer.read(2).unpack("CC")
    length = second & 0x7F
    length = peer.read(2).unpack1("n") if length == 126
    length = peer.read(8).unpack1("Q>") if length == 127
    key = peer.read(4).unpack1("L")
    text = peer.read(length).ljust(length + 3, "\0").unpack("L*").map { |word| word ^ key }.pack("L*")
    [first & 0x0F, second[7], text.byteslice(0, length)]
  end

  def test_shakes_hands_at_the_urls_path
    connected(path: "/probe?x=1") do |_connection, _peer, head|
      assert_match(%r{\AGET /probe\?x=1 HTTP/1\.1\r\nHost: 127\.0\.0\.1:\d+\r\n}, head)
    end
    connected(path: "") { |_connection, _peer, head| assert_match(%r{\AGET / HTTP}, head) }
  end

  def test_sends_masked_text_of_every_length
    connected do |connection, peer|
      [0, 1, 2, 3, 4, 125, 126, 65_535, 65_536, 70_001].each do |length|
        text = ("a".."z").cycle.first(length).join
        sending = Thread.new { connection.send(text) }
        assert_equal [0x1, 1, text], frame_from(peer)
        sending.join
      end
    end
  end

  def test_reads_text_whole_or_in_parts_and_answers_a_ping_between_them
    connected do |connection, peer|
      peer.write([0x01, 2].pack("CC"), "\xC2\xA3".b, [0x89, 2].pack("CC"), "hi", [0x80, 1].pack("CC"), "5")
      peer.write([0x81, 126, 300].pack("CCn"), "x" * 300)
      assert_equal "£5", connection.receive
      assert_equal [0xA, 1, "hi"], frame_from(peer)
      assert_equal "x" * 300, connection.receive
    end
  end

  def test_reads_a_message_of_any_length
    connected do |connection, peer|
      [0, 1, 125, 126, 127, 128, 65_535, 65_536].each do |length|
        head = if length < 126 then [0x81, length].pack("CC")
               elsif length < 65_536 then [0x81, 126, length].pack("CCn")
               else [0x81, 127, length].pack("CCQ>")
               end
        # In one string: on Windows, Ruby sends nothing until later when the last of several is empty.
        writing = Thread.new { peer.write(head + "x" * length) }
        received = begin
          connection.receive
        rescue Connection::Closed => e
          flunk "#{length} characters: #{e.message}. The writer: #{writing.status.inspect} #{writing.backtrace}"
        end
        assert_equal length, received.length
        writing.join
      end
    end
  end

  def test_says_why_the_daemon_closed_it
    connected do |connection, peer|
      peer.write([0x88, 11, 4000].pack("CCn"), "bad token")
      assert_equal "bad token", assert_raises(Connection::Closed) { connection.receive }.message
      assert_equal [0x8, 1, [4000].pack("n")], frame_from(peer)
      assert_predicate connection, :closed?
      connection.send("nothing happens")
    end
  end

  # Writes a message in two halves, as a socket does whose buffer is full.
  # How much a buffer takes at once differs from one system to another.
  module Halting
    def write(data)
      half = data.bytesize / 2
      super(data.byteslice(0, half))
      sleep 0.3
      super(data.byteslice(half..))
    end
  end

  def test_a_timeout_does_not_cut_a_message_short
    connected do |connection, peer|
      connection.instance_variable_get(:@socket).extend(Halting)
      sending = Thread.new { Timeout.timeout(0.1) { connection.send("a long message") } }
      sending.report_on_exception = false
      assert_equal [0x1, 1, "a long message"], frame_from(peer)
      assert_raises(Timeout::Error) { sending.join }
      connection.send("next")
      assert_equal [0x1, 1, "next"], frame_from(peer)
    end
  end

  def test_a_thread_that_sends_as_the_connection_closes_goes_on
    connected do |connection, _peer|
      connection.instance_variable_get(:@socket).setsockopt(:SOCKET, :SNDBUF, 4096)
      sending = Thread.new { connection.send("x" * 1_000_000) }
      sending.report_on_exception = false
      Thread.pass while sending.status == "run"
      connection.drop("the probe stopped")
      sending.join
    end
  end

  def test_gives_up_on_a_daemon_that_does_not_answer
    connected(timeout: 0.05) do |connection, _peer|
      assert_raises(Connection::Closed) { connection.receive }
    end
    assert_raises(Connection::Closed) { Connection.open("wss://127.0.0.1:1/", 1) }
    assert_raises(SystemCallError) { Connection.open("ws://127.0.0.1:1/", 1) }
  end
end
