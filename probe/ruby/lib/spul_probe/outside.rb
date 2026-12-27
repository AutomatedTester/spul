# frozen_string_literal: true

require "socket"
require_relative "constants"
require_relative "wrapping"

module SpulProbe
  # Requests to other machines. Spul answers them through a proxy that it
  # names, with a certificate to trust, in the variables most clients follow.
  # This makes the clients with settings of their own follow it too, and
  # refuses any other connection that leaves this machine. See spec/services.md,
  # "Requests to the outside".
  module Outside
    MAIN = Ractor.current
    # How many addresses it keeps the names of.
    NAMES = 1000

    @names = {}

    module_function

    # Whether a name or an address is this machine's.
    def here?(host)
      name = host.to_s
      return true if name.empty? || name.match?(/\A(.+\.)?localhost\.?\z/i)

      # A name with an address elsewhere too could be connected to there.
      Addrinfo.getaddrinfo(name.delete_prefix("[").delete_suffix("]"), nil, nil, :STREAM).all? { |address| ours?(address) }
    rescue SocketError
      false
    end

    def ours?(address)
      return true unless address.ip?

      address = address.ipv6_to_ipv4 || address
      address.ipv4_loopback? || address.ipv6_loopback? || address.ipv6_unspecified? || address.ip_address == "0.0.0.0" ||
        Socket.ip_address_list.any? { |own| own.ip_address == address.ip_address }
    end

    # Keeps the name an address was looked up by, for a client that looks its
    # host up and then connects to the address.
    def looked_up(name, address)
      return unless name.is_a?(String) && name != address && Ractor.current.equal?(MAIN)

      @names.delete(address)
      @names[address] = name
      @names.shift if @names.size > NAMES
    end

    def name_of(address) = (Ractor.current.equal?(MAIN) && @names[address]) || address

    def check(host, port)
      refuse(name_of(host.to_s), port) unless here?(host)
    end

    def check_address(socket, address)
      address = Addrinfo.new(address) unless address.is_a?(Addrinfo)
      return if ours?(address)
      # To connect a datagram socket sends nothing.
      return unless socket.getsockopt(:SOCKET, :TYPE).int == Socket::SOCK_STREAM

      refuse(name_of(address.ip_address), address.ip_port)
    end

    def refuse(host, port)
      number = Integer(port, exception: false) || Socket.getservbyname(port.to_s)
      # A Ractor cannot use the probe, which has reported it as escaped.
      report(host, number) if Ractor.current.equal?(MAIN) && number.between?(1, 65_535)
      raise Errno::ECONNREFUSED, "Spul refused a connection to #{host}:#{number}, which does not go through its HTTP proxy"
    end

    def report(host, port)
      Service.current&.blocked(host, port)
    rescue ThreadError
      nil # In a signal handler, which may take no lock.
    end

    # Where Spul's proxy for a kind of URL listens, as [host, port].
    def proxy(scheme)
      url = ENV["#{scheme}_proxy"] || ENV["#{scheme.upcase}_PROXY"]
      host, port = url&.match(%r{\Ahttp://(?:[^/@]*@)?(\[[^\]]+\]|[^/:]+):(\d+)}i)&.captures
      [host.delete_prefix("[").delete_suffix("]"), Integer(port)] if host
    end

    # The ways to look a host up: Addrinfo's, Socket's, IPSocket's (which
    # TCPSocket has too) and the resolv library's.
    module AddrinfoLookup
      def getaddrinfo(name, *, **)
        super.each { |found| Outside.looked_up(name, found.ip_address) if found.ip? }
      end
    end

    module SocketLookup
      def getaddrinfo(name, *)
        super.each { |found| Outside.looked_up(name, found[3]) }
      end
    end

    module AddressLookup
      def getaddress(name) = super.tap { |address| Outside.looked_up(name, address) }
    end

    module ResolvLookup
      def each_address(name)
        super do |address|
          Outside.looked_up(name.to_s, address.to_s)
          yield address
        end
      end
    end

    # TCPSocket, which knows the name it is given.
    module Named
      def initialize(host = nil, port = nil, *, **)
        Outside.check(host, port)
        super
      end
    end

    # Socket.tcp, which does too.
    module Tcp
      def tcp(host, port, *, **, &)
        Outside.check(host, port)
        super
      end
    end

    # Socket, which is given an address.
    module Addressed
      def connect(address)
        Outside.check_address(self, address)
        super
      end

      def connect_nonblock(address, **)
        Outside.check_address(self, address)
        super
      end
    end

    # Net::HTTP takes a proxy, or nil for none, in place of the variables.
    module NetHttp
      private

      def connect
        if Outside.here?(address)
          # The variables do not name every address this machine has.
          @proxy_from_env = false
        elsif Outside.proxy(use_ssl? ? "https" : "http")
          @proxy_from_env = true
          @proxy_uri = @proxy_use_ssl = nil
        end
        super
      end
    end

    # A request of the http gem, which has a proxy only when told of one.
    module HttpGem
      def proxy
        return @spul_proxy if defined?(@spul_proxy)

        host, port = Outside.proxy(uri.scheme.to_s)
        ours = { proxy_address: host, proxy_port: port }
        @spul_proxy = if host && !Outside.here?(uri.host) then ours
                      # Handed on by the request that this one is redirected from.
                      elsif super == ours then {}
                      else super
                      end
      end
    end

    # A connection through the proxy trusts the certificate Spul made, also
    # when the client brings certificates of its own.
    module Tls
      def initialize(io, context = nil, *, **)
        Tls.trust(context) if context && Tls.to_proxy?(io)
        super
      end

      def self.to_proxy?(io)
        socket = io.to_io if io.respond_to?(:to_io)
        return false unless socket.is_a?(BasicSocket)

        address = socket.remote_address
        address.ip? && [address.ip_address, address.ip_port] == Outside.proxy("https")
      rescue SystemCallError, IOError
        false
      end

      def self.trust(context)
        file = ENV["SSL_CERT_FILE"]
        return unless file && (context.cert_store || context.ca_file || context.ca_path)

        store = context.cert_store || (context.cert_store = OpenSSL::X509::Store.new)
        return if store.instance_variable_defined?(:@spul_trusted)

        store.add_file(file)
        store.instance_variable_set(:@spul_trusted, true)
      rescue FrozenError, OpenSSL::X509::StoreError
        nil # Then the connection fails, and says why.
      end
    end

    # Without a proxy, or in an open world, requests go where they always did.
    def self.install
      return if ENV["SPUL_OUTSIDE"] == "open" || !proxy("https")

      Wrapping.wrap(Addrinfo.singleton_class, AddrinfoLookup)
      Wrapping.wrap(Socket.singleton_class, SocketLookup)
      Wrapping.wrap(IPSocket.singleton_class, AddressLookup)
      Constants.on("Resolv") { |resolv| Wrapping.wrap(resolv, ResolvLookup) }
      Constants.on("Resolv::DNS") { |dns| Wrapping.wrap(dns, ResolvLookup) }
      Wrapping.wrap(TCPSocket, Named)
      Wrapping.wrap(Socket.singleton_class, Tcp)
      Wrapping.wrap(Socket, Addressed)
      Constants.on("Net::HTTP") { |http| Wrapping.wrap(http, NetHttp) }
      Constants.on("HTTP::Request") { |request| Wrapping.wrap(request, HttpGem) }
      Constants.on("OpenSSL::SSL::SSLSocket") { |socket| Wrapping.wrap(socket, Tls) }
    end
  end
end
