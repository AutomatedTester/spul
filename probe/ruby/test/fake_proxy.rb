# frozen_string_literal: true

require "openssl"
require "socket"
require "tmpdir"

# Spul's proxy for one test: it answers each request in the name of the host
# asked for, and keeps what it was asked.
class FakeProxy
  attr_reader :asked

  def self.run
    Dir.mktmpdir do |dir|
      proxy = new(dir)
      yield proxy
    ensure
      proxy&.close
    end
  end

  def initialize(dir)
    @asked = Queue.new
    @key = OpenSSL::PKey::EC.generate("prime256v1")
    @authority = certificate("Spul", nil, "basicConstraints" => "critical,CA:TRUE", "keyUsage" => "critical,keyCertSign")
    @file = File.join(dir, "trusted.pem")
    File.write(@file, @authority.to_pem)
    # What a library brings of its own, which knows nothing of Spul.
    @theirs = File.join(dir, "theirs.pem")
    File.write(@theirs, certificate("Theirs", nil, "basicConstraints" => "critical,CA:TRUE").to_pem)
    @server = TCPServer.new("127.0.0.1", 0)
    @accepting = Thread.new { loop { Thread.new(@server.accept) { |client| serve(client) } } }
    @accepting.report_on_exception = false
  end

  # The variables Spul tells a service of it with, and THEIRS, a file of
  # certificates that does not have the proxy's.
  def env
    url = "http://127.0.0.1:#{@server.addr[1]}"
    here = "localhost,127.0.0.1,::1"
    { "HTTP_PROXY" => url, "http_proxy" => url, "HTTPS_PROXY" => url, "https_proxy" => url,
      "NO_PROXY" => here, "no_proxy" => here, "SSL_CERT_FILE" => @file, "THEIRS" => @theirs }
  end

  def close
    @accepting.kill
    @server.close
  end

  private

  def certificate(name, issuer, extensions)
    made = OpenSSL::X509::Certificate.new
    made.version = 2
    made.serial = rand(1..2**64)
    made.subject = OpenSSL::X509::Name.new([["CN", name]])
    made.issuer = issuer ? issuer.subject : made.subject
    made.public_key = @key
    made.not_before = Time.utc(1990)
    made.not_after = Time.utc(2100)
    factory = OpenSSL::X509::ExtensionFactory.new(issuer || made, made)
    extensions.each { |key, value| made.add_extension(factory.create_extension("#{key} = #{value}")) }
    made.sign(@key, "SHA256")
  end

  def serve(client)
    method, target, = client.gets.split
    nil until client.gets == "\r\n"
    if method == "CONNECT"
      client.write("HTTP/1.1 200 Connected\r\n\r\n")
      client = answer_as(target.delete_suffix(":443"), client)
      method, path, = client.gets.split
      nil until client.gets == "\r\n"
      target = "https://#{target.delete_suffix(":443")}#{path}"
    end
    @asked << "#{method} #{target}"
    client.write("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
  rescue SystemCallError, OpenSSL::SSL::SSLError => e
    @asked << "#{target}: #{e.message}"
  ensure
    client.close
  end

  # Takes up TLS as the host.
  def answer_as(host, client)
    context = OpenSSL::SSL::SSLContext.new
    context.add_certificate(certificate(host, @authority, "subjectAltName" => "DNS:#{host}"), @key)
    OpenSSL::SSL::SSLSocket.new(client, context).tap do |secure|
      secure.sync_close = true
      secure.accept
    end
  end
end
