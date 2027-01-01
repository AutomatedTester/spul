# frozen_string_literal: true

require_relative "constants"
require_relative "postgres"
require_relative "trace"
require_relative "work"
require_relative "wrapping"

module SpulProbe
  # The statements a service runs on MySQL or MariaDB through mysql2 or
  # trilogy, and so through Active Record. Each is work while it runs, and is
  # recorded once it has succeeded, as it was given to the driver. Opening a
  # connection is work too.
  #
  # SQL reads the session's clock: before a statement, its connection is told
  # the time, if that is another than the one it was told last.
  module Mysql
    # A quoted text or name, which stays as it is, or a run of whitespace. In
    # text, a backslash takes the character after it with it. One that never
    # ends, as of an apostrophe in a comment, goes to the end: to look on from
    # each quote in turn would take for ever.
    TOKENS = /'(?>(?:[^'\\]+|\\.|'')*)(?:'|\\?\z)|"(?>(?:[^"\\]+|\\.|"")*)(?:"|\\?\z)|`[^`]*(?:`|\z)|\s+/m
    USE = /\AUSE (?:`((?:[^`]|``)+)`|([^\s;`]+)) ?;?\z/i
    # The last second a server's clock can be told, in January 2038.
    LAST_SECOND = (2**31) - 1
    # The database of a connection that has none.
    NONE = "(none)"

    # What the probe knows of a connection's session with its server: the
    # database it is in, and the time it was told last, on which of the
    # server's threads. mysql2 may open a lost connection again by itself.
    Session = Struct.new(:database, :told)

    module_function

    # A statement as its record keeps it: whitespace outside quotes as one
    # space, with none at either end.
    def statement(text)
      text = text.to_s
      text = text.encoding == Encoding::BINARY ? text.dup.force_encoding(Encoding::UTF_8) : text.encode(Encoding::UTF_8, invalid: :replace, undef: :replace)
      text.scrub.gsub(TOKENS) { |token| token.start_with?("'", '"', "`") ? token : " " }.strip
    end

    # Runs the block, which opens the connection, and then keeps its session.
    def opening(connection, database)
      name = database.to_s
      connection.instance_variable_set(:@spul_session, Session.new(name.empty? ? nil : name))
      Postgres.connecting(name.empty? ? nil : name) { Postgres.quietly { yield } }
    end

    # Of a connection made in a way the probe does not know, nothing is known.
    def session(connection)
      connection.instance_variable_get(:@spul_session) || connection.instance_variable_set(:@spul_session, Session.new)
    end

    # Tells the connection the time with the block, if it has to be.
    def tell(connection, thread = nil)
      probe = Service.current
      clock = probe&.clock
      return if clock.nil? || clock.released?

      wanted = clock.now / 1000.0
      # To the server, 0 is the real time.
      time = format("%.6f", wanted.clamp(1, LAST_SECOND))
      unless wanted.between?(1, LAST_SECOND)
        probe.escaped("SET timestamp", "MySQL and MariaDB have no time before 1970 or after 19 January 2038")
      end
      session = session(connection)
      return if session.told == [thread, time]

      session.told = nil
      # What goes wrong is the application's to hear: its statement would have
      # met the same.
      yield "SET timestamp = #{time}"
      session.told = [thread, time]
    end

    # Runs a statement, which is what the block does, and returns its result.
    # `rows` says how many it returned or changed, and `telling` tells the
    # connection the time first.
    def query(connection, text, rows, telling)
      probe = Service.current
      text = recorded(text)
      session = session(connection)
      if Thread.current[Postgres::QUIET] || text.delete("; ").empty? || !probe&.connected? || Postgres.bookkeeping?
        telling.call
        return yield.tap { used(session, text) }
      end

      trace = Trace.current
      database = session.database || NONE
      began = probe.now
      probe.work.during("message", "query #{database}: #{text}", trace_id: trace&.trace_id) do
        telling.call
        result = Postgres.quietly { yield }
        used(session, text)
        next result if Thread.current[Postgres::SCHEMA]

        probe.record({ kind: "query", database:, statement: text, rows: rows.call(result) || 0,
                       duration_ms: [probe.now - began, 0].max }, trace)
        result
      end
    end

    # What is recorded never stops the statement: a long one can take longer
    # than the application lets an expression take.
    def recorded(text)
      statement(text)
    rescue StandardError
      text.to_s.b.force_encoding(Encoding::UTF_8).scrub
    end

    # A connection that changes its database with a statement does not say so.
    def used(session, text)
      name = USE.match(text) or return
      session.database = (name[1] || name[2]).gsub("``", "`")
    end

    # Asks a Mysql2::Client something of the probe's own, past what the
    # application or a library has made of its `query`.
    def ask(client, sql)
      Thread.handle_interrupt(::Mysql2::Util::TIMEOUT_ERROR_NEVER) do
        client.send(:_query, sql, client.query_options.merge(as: :array, async: false, stream: false))
      end
    end

    # Tells one the time, if it has to be. One that is closed says so itself.
    def tell_client(client)
      tell(client, client.thread_id) { |time| ask(client, time) } unless client.closed?
    end

    # Mysql2::Client's methods that run a statement.
    module Mysql2Client
      def initialize(options = {}, *)
        named = options.is_a?(Hash) ? options.transform_keys(&:to_s) : {}
        Mysql.opening(self, named["database"] || named["dbname"] || named["db"]) do
          super
          # An option file can name it, which the C library alone reads.
          if Mysql.session(self).database.nil? && (named["default_file"] || named["default_group"])
            Mysql.session(self).database = Mysql.ask(self, "SELECT DATABASE()").first&.first
          end
        end
      end

      def query(sql, options = {})
        telling = -> { Mysql.tell_client(self) }
        if options.fetch(:async) { query_options[:async] }
          # Its answer is fetched later, and may never be.
          telling.call
          return super.tap { Mysql.used(Mysql.session(self), Mysql.recorded(sql)) }
        end

        Mysql.query(self, sql, ->(result) { result ? result.count : affected_rows }, telling) { super }
      end

      def prepare(sql)
        super.tap { |statement| statement.instance_variable_set(:@spul_prepared, [self, sql]) }
      end

      def select_db(name)
        super.tap { Mysql.session(self).database = name.to_s }
      end
    end

    # Mysql2::Statement's.
    module Mysql2Statement
      def execute(...)
        client, sql = @spul_prepared
        return super unless client

        telling = -> { Mysql.tell_client(client) }
        Mysql.query(client, sql, ->(result) { result ? result.count : affected_rows }, telling) { super }
      end
    end

    # Trilogy's.
    module Client
      def initialize(options = {}, *)
        Mysql.opening(self, options[:database]) { super }
      end

      def query(sql)
        telling = -> { Mysql.tell(self) { |time| super(time) } }
        Mysql.query(self, sql, ->(result) { Mysql.count(result) }, telling) { super }
      end

      # The driver asks for it.
      def connected_host = Postgres.quietly { super }

      def change_db(name)
        super.tap { Mysql.session(self).database = name.to_s }
      end

      def select_db(name)
        super.tap { Mysql.session(self).database = name.to_s }
      end
    end

    # How many rows a result of trilogy's has, or has changed.
    def count(result)
      columns = result.fields.size
      return result.affected_rows if columns.zero?

      # With QUERY_FLAGS_FLATTEN_ROWS, all there is in them is in one list.
      rows = result.rows
      rows.first.is_a?(Array) ? rows.size : rows.size / columns
    end

    def self.install
      Constants.on("Mysql2::Client") { |client| Wrapping.wrap(client, Mysql2Client) }
      Constants.on("Mysql2::Statement") { |statement| Wrapping.wrap(statement, Mysql2Statement) }
      Constants.on("Trilogy") { |client| Wrapping.wrap(client, Client) }
    end
  end
end
