# frozen_string_literal: true

require_relative "constants"
require_relative "postgres"
require_relative "trace"
require_relative "wrapping"

module SpulProbe
  # What a service asks SQLite through the sqlite3 gem, which Active Record
  # uses too, and the time that SQLite tells it.
  #
  # A statement gives its rows one at a time. It is recorded once it has given
  # the last, is reset or closed before, or once another is asked after rows of it
  # were taken by hand. It runs on the thread that asks for
  # it, so it is no work.
  #
  # SQLite reads the machine's clock for `datetime('now')`,
  # `CURRENT_TIMESTAMP` and the like. Under a virtual clock each connection is
  # given functions of the same names, which SQLite then calls wherever one is:
  # in a query, a column's default, a trigger or a view. They ask SQLite's own,
  # on a database in memory, with the session's time in the place of `now`.
  module Sqlite
    COMMENTS = %r{(?:\s|--[^\n]*(?:\n|\z)|/\*(?:[^*]|\*(?!/))*\*/)*}
    # Text of which each statement is a PRAGMA.
    PRAGMA = /\A(?:#{COMMENTS}pragma\b[^;]*(?:;|\z))+#{COMMENTS}\z/i

    # A statement that runs.
    class Asked
      def initialize(probe, connection, statement)
        @probe = probe
        @connection = connection
        @database = connection.spul_file
        @statement = statement
        @trace = Trace.current
        @began = probe.now
        @changed = connection.total_changes
        @rows = 0
      end

      def took(rows) = @rows += rows

      # It failed, so it is not recorded.
      def failed = @done = true

      # Active Record's own, about the types and tables there are, are left out.
      def done(script: false)
        return if @done || Thread.current[Postgres::SCHEMA]

        @done = true

        # SQLite counts what the last statement to change something did.
        @rows = @connection.changes if @rows.zero? && !script && !@connection.closed? && @connection.total_changes != @changed
        @probe.record({ kind: "query", database: @database, statement: @statement, rows: @rows,
                        duration_ms: [@probe.now - @began, 0].max }, @trace)
      end
    end

    # SQLite's functions for the time, as of the probe's clock.
    module Time
      # The argument of each that says which.
      AT = { "date" => 0, "time" => 0, "datetime" => 0, "julianday" => 0, "unixepoch" => 0, "strftime" => 1 }.freeze
      # What SQL's keywords for the time call, and what gives the same.
      KEYWORDS = { "current_timestamp" => "datetime", "current_date" => "date", "current_time" => "time" }.freeze
      # SQLITE_UTF8; that the same arguments give the same answer, as an index
      # and a generated column take no others (SQLITE_DETERMINISTIC); and that a
      # schema that is not trusted may ask them too (SQLITE_INNOCUOUS).
      FLAGS = 0x1 | 0x800 | 0x200000
      REFERENCE = :spul_sqlite
      NOW = %w[now].freeze
      TO_THE_MS = %w[subsec subsecond].freeze

      module_function

      def give(connection, clock)
        AT.each do |name, at|
          connection.define_function_with_flags(name, FLAGS) { |*args| ask(name, timed(args, at, clock)) }
        end
        connection.define_function_with_flags("timediff", FLAGS) do |*args|
          ask("timediff", args.map { |arg| word?(arg, NOW) || word?(arg, TO_THE_MS) ? now(clock) : arg })
        end
        KEYWORDS.each do |name, does|
          connection.define_function_with_flags(name, FLAGS) { |*| ask(does, [now(clock)]) }
        end
      end

      def timed(args, at, clock)
        args << "now" if args.size == at
        if word?(args[at], NOW)
          args[at] = now(clock)
        elsif word?(args[at], TO_THE_MS)
          # In the time's place, these are the time that it is, to the ms.
          args.insert(at, now(clock))
        end
        args
      end

      def word?(value, words) = value.is_a?(String) && words.include?(value.downcase)

      # As SQLite reads it, to the ms.
      def now(clock)
        ms = clock.now.floor
        ::Time.at(ms / 1000, ms % 1000, :millisecond, in: "UTC").strftime("%Y-%m-%d %H:%M:%S.%L")
      end

      def ask(name, args)
        Postgres.quietly do
          database, statements = reference
          statement = statements[[name, args.size]] ||= database.prepare("SELECT #{name}(#{(["?"] * args.size).join(", ")})")
          begin
            statement.bind_params(*args)
            statement.step.first
          ensure
            statement.reset!
          end
        end
      end

      # A database in memory for each thread, whose functions are SQLite's own.
      # The gem closes, in a forked process, those that can be written to.
      def reference
        thread = Thread.current
        found = thread.thread_variable_get(REFERENCE)
        return found if found && !found.first.closed?

        found = [::SQLite3::Database.new(":memory:", readonly: true), {}]
        thread.thread_variable_set(REFERENCE, found)
        found
      end
    end

    # Runs a script, which is what the block does: one record, whatever is in it.
    def self.script(connection, sql)
      asked = asked(connection, sql)
      result = Postgres.quietly { yield }
      asked&.done(script: true)
      result
    end

    # What was asked, unless that is not to be recorded.
    def self.asked(connection, sql)
      return if Thread.current[Postgres::QUIET]

      connection.spul_asks(nil)
      probe = Service.current
      return unless probe&.connected?

      sql = readable(sql)
      return if sql.match?(PRAGMA)

      text = Postgres.statement(sql)
      Asked.new(probe, connection, text) unless text.empty? || Postgres.bookkeeping?
    end

    def self.readable(sql)
      sql = sql.dup.force_encoding(Encoding::UTF_8) if sql.encoding == Encoding::BINARY
      sql.encode(Encoding::UTF_8, invalid: :replace, undef: :replace).scrub
    end

    module Database
      def initialize(*args, &block)
        return super if Thread.current[Postgres::QUIET]

        # What is done in the block comes before `initialize` is over.
        using = block && lambda do |connection|
          Sqlite.met(connection)
          block.call(connection)
        end
        super(*args, &using)
        Sqlite.met(self) unless block
      end

      def execute_batch(sql, *rest) = Sqlite.script(self, sql.to_s) { super }

      def execute_batch2(sql, &block) = Sqlite.script(self, sql.to_s) { super }

      def close(...)
        spul_asks(nil)
        super
      end

      # What some rows were taken of by hand is over once another is asked.
      def spul_asks(asked)
        before = @spul_asked
        @spul_asked = asked
        before&.done unless before.equal?(asked)
      end

      # The file's absolute path, with its links followed.
      def spul_file
        @spul_file ||= begin
          file = filename.to_s
          file.empty? ? ":memory:" : File.realpath(file)
        rescue SystemCallError
          file
        end
      end
    end

    # Gives a connection the session's time, before the service has it.
    def self.met(connection)
      clock = Service.current&.clock or return
      Time.give(connection, clock)
    rescue StandardError => e
      Service.current&.escaped("sqlite3", "SQLite's functions for the time give the real time: #{e.message}")
    end

    module Statement
      def initialize(connection, sql, *)
        super
        @spul_connection = connection
        @spul_sql = Sqlite.readable(sql.to_s).delete_suffix(Sqlite.readable(remainder.to_s))
      end

      def step
        row = spul_run(->(_) { done? ? 0 : 1 }) { super }
        @spul_connection.spul_asks(@spul_asked) if @spul_asked && !@spul_loops
        row
      end

      def each(&block) = spul_loop { super(&block) }

      # Takes rows until there are no more, whatever else is asked meanwhile.
      def spul_loop
        before = @spul_loops
        @spul_loops = true
        yield
      ensure
        @spul_loops = before
      end

      # Its rows at once, which the gem has in C.
      def to_a = spul_run(:size.to_proc) { super }

      def reset!(...)
        spul_done
        super
      ensure
        @spul_runs = false
      end

      def close(...)
        spul_done
        super
      end

      private

      def to_a_hash = spul_run(:size.to_proc) { super }

      # Takes some of its rows, which is what the block does. `count` says how
      # many, of what that gives.
      def spul_run(count)
        return yield if @spul_within

        unless @spul_runs || done?
          @spul_runs = true
          @spul_asked = Sqlite.asked(@spul_connection, @spul_sql)
        end
        begin
          @spul_within = true
          taken = yield
        rescue ::SQLite3::Exception
          @spul_asked&.failed
          @spul_asked = nil
          @spul_runs = false
          raise
        ensure
          @spul_within = false
        end
        @spul_asked&.took(count.call(taken))
        spul_done if done?
        taken
      end

      def spul_done
        asked = @spul_asked
        @spul_asked = nil
        asked&.done
      end
    end

    module ResultSet
      def each(&block) = block ? @stmt.spul_loop { super } : super

      def each_hash(&block) = block ? @stmt.spul_loop { super } : super
    end

    def self.install
      Constants.on("SQLite3::Database") { |database| Wrapping.wrap(database, Database) }
      Constants.on("SQLite3::Statement") { |statement| Wrapping.wrap(statement, Statement) }
      Constants.on("SQLite3::ResultSet") { |rows| Wrapping.wrap(rows, ResultSet) }
    end
  end
end
