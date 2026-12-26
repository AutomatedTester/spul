# frozen_string_literal: true

require_relative "active_job"
require_relative "callers"
require_relative "constants"
require_relative "http"
require_relative "jobs"
require_relative "trace"
require_relative "work"
require_relative "wrapping"

module SpulProbe
  # The queries a service runs through pg, which Active Record uses too. Each
  # is work, a message sent and not yet answered, while it runs, and is
  # recorded once it has succeeded. Opening a connection is work too: what the
  # service is about to ask is still to come.
  module Postgres
    # A quoted literal or name, which stays as it is, or a run of whitespace.
    TOKENS = /'(?:[^']|'')*'|"(?:[^"]|"")*"|\s+/
    QUIET = :spul_quiet
    SCHEMA = :spul_schema

    module_function

    # A statement as its record keeps it: whitespace outside quotes as one
    # space, with none at either end.
    def statement(text)
      text.to_s.scrub.gsub(TOKENS) { |token| token.start_with?("'", '"') ? token : " " }.strip
    end

    # Runs the block with its queries neither work nor recorded.
    def quietly
      before = Thread.current[QUIET]
      Thread.current[QUIET] = true
      yield
    ensure
      Thread.current[QUIET] = before
    end

    # Whether this is a queue library's own query, which it runs on real time,
    # another number of times in each run: neither a request's nor a job's, nor
    # one that puts the application's job on the queue.
    def bookkeeping?
      thread = Thread.current
      !thread[Http::Served::KEY] && !thread[Jobs::RUNNING] && !thread[ActiveJob::ENQUEUING] && Callers.queue?
    end

    # Runs a query, which is what the block does, and returns its result.
    def query(connection, text)
      probe = Service.current
      text = statement(text)
      # Nothing but `;` is how Active Record asks whether a connection lives.
      return yield if Thread.current[QUIET] || text.delete("; ").empty? || !probe&.connected? || bookkeeping?

      trace = Trace.current
      database = connection.db
      began = probe.now
      probe.work.during("message", "query #{database}: #{text}", trace_id: trace&.trace_id) do
        # What it calls in turn is the same query.
        result = quietly { yield }
        next result if Thread.current[SCHEMA]

        probe.record({ kind: "query", database:, statement: text, rows: result.cmd_tuples,
                       duration_ms: [probe.now - began, 0].max }, trace)
        result
      end
    end

    # Runs the block, which opens a connection to a database, and gives it what
    # to call once that is open, if it goes on to do more.
    def connecting(database)
      probe = Service.current
      return yield(-> {}) if Thread.current[QUIET] || !probe&.connected? || bookkeeping?

      opened = nil
      begin
        Work.uninterrupted do
          opened = probe.work.add("message", ["connect", database].compact.join(" "), trace_id: Trace.current&.trace_id)
        end
        yield opened
      ensure
        opened&.call
      end
    end

    NAME = /[\w.-]+/
    # A URL whose password holds a `/` or `?` that is not escaped has part of it
    # where the name would be, and an `@` after that.
    URL = %r{\A\w+://(?:[^/?#@]*@)?[^/?#@:]*(?::\d+)?/(#{NAME})(?:\?[^@]*)?\z}
    OPTIONS = /\A[^']*?(?<!\S)dbname\s*=\s*(#{NAME})(?!\S)[^']*\z/

    # The database that these arguments of PG.connect name, or nil where that
    # is not plain. It may be shown, and a password may not.
    def named(args, options)
      options = args.last if args.last.is_a?(Hash)
      name = options[:dbname] || options["dbname"]
      return name.to_s[/\A#{NAME}\z/] if name

      text = args.first.to_s
      text[URL, 1] || text[OPTIONS, 1] if args.one?
    end

    # PG::Connection's own methods that open a connection.
    module Opening
      %i[new connect open setdb setdblogin async_connect sync_connect].each do |name|
        define_method(name) do |*args, **options, &block|
          Postgres.connecting(Postgres.named(args, options)) do |opened|
            # What the block does with the connection is not opening it.
            using = block && lambda do |connection|
              opened.call
              block.call(connection)
            end
            super(*args, **options, &using)
          end
        end
      end
    end

    # PG::Connection's methods that run a query and wait for its answer, or
    # connect again.
    module Connection
      %i[exec query async_exec async_query sync_exec exec_params async_exec_params sync_exec_params].each do |name|
        define_method(name) do |sql, *rest, &block|
          Postgres.pass(Postgres.query(self, sql) { super(sql, *rest, &nil) }, block)
        end
      end

      %i[reset async_reset sync_reset].each do |name|
        define_method(name) { Postgres.connecting((db unless finished?)) { super() } }
      end

      %i[exec_prepared async_exec_prepared sync_exec_prepared].each do |name|
        define_method(name) do |statement, *rest, &block|
          text = @spul_statements&.fetch(statement.to_s, nil) || "EXECUTE #{statement}"
          Postgres.pass(Postgres.query(self, text) { super(statement, *rest, &nil) }, block)
        end
      end

      %i[prepare async_prepare sync_prepare].each do |name|
        define_method(name) do |statement, sql, *rest|
          super(statement, sql, *rest).tap { (@spul_statements ||= {})[statement.to_s] = sql }
        end
      end
    end

    # pg ends its connection class by picking which methods `exec` and the
    # others are, and fails to if something has defined them already. So the
    # class is instrumented once it has picked.
    module Picking
      def async_api=(...)
        super
        return if include?(Connection)

        Wrapping.wrap(self, Connection)
        Wrapping.wrap(singleton_class, Opening)
      end
    end

    # As pg does with a block: gives it the result, and clears that after.
    def pass(result, block)
      return result unless block

      begin
        block.call(result)
      ensure
        result.clear
      end
    end

    # Active Record's own queries, about the types and tables there are, are
    # work but not recorded. It runs them for each connection its pool opens,
    # and how many that is depends on which requests happened to overlap.
    module Schema
      private

      def log(sql, name = "SQL", ...)
        # One may begin the application's transaction on its way, which is not
        # Active Record's own.
        thread = Thread.current
        before = thread[SCHEMA]
        thread[SCHEMA] = name == "SCHEMA"
        super
      ensure
        thread[SCHEMA] = before
      end
    end

    def self.install
      Constants.on("PG::Connection") { |connection| connection.singleton_class.prepend(Picking) }
      Constants.on("ActiveRecord::ConnectionAdapters::AbstractAdapter") { |adapter| Wrapping.wrap(adapter, Schema) }
    end
  end
end
