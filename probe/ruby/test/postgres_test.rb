# frozen_string_literal: true

require "minitest/autorun"
require "fileutils"
require "tmpdir"
require_relative "fake_daemon"
require_relative "../lib/spul_probe/postgres"

# A Postgres server for the tests that need one, stopped when they are done.
module TestPostgres
  module_function

  # Its URL, or nil with why there is none in `missing`.
  def url = @url ||= missing ? nil : start

  def missing
    return @missing if defined?(@missing)

    @missing = look
    raise @missing if @missing && ENV["SPUL_REQUIRE_POSTGRES"] == "1"

    @missing
  end

  def look
    return "Postgres will not run as root" if Process.uid.zero? && !Gem.win_platform?

    @bin = [ENV["SPUL_POSTGRES_BIN"], *Dir["/usr/lib/postgresql/*/bin"].sort.reverse, *ENV["PATH"].split(File::PATH_SEPARATOR),
            *Dir["C:/Program Files/PostgreSQL/*/bin"]].compact.find { |dir| Dir["#{dir}/initdb{,.exe}"].any? }
    "no Postgres here" unless @bin
  end

  def start
    dir = Dir.mktmpdir("spul-pg")
    port = TCPServer.open("127.0.0.1", 0) { |server| server.addr[1] }
    run("initdb", "--pgdata", "#{dir}/data", "--username", "postgres", "--auth", "trust", "--no-sync", "--encoding", "UTF8", "--locale", "C")
    options = "-h 127.0.0.1 -p #{port} -c fsync=off"
    options += " -k #{dir}" unless Gem.win_platform?
    run("pg_ctl", "start", "--wait", "--pgdata", "#{dir}/data", "--log", "#{dir}/log", "-o", options)
    Minitest.after_run do
      run("pg_ctl", "stop", "--pgdata", "#{dir}/data", "-m", "immediate")
      FileUtils.rm_rf(dir)
    end
    "postgres://postgres@127.0.0.1:#{port}/postgres"
  end

  def run(program, *args)
    # Not a pipe, which the server would hold open.
    system(File.join(@bin, program), *args, out: File::NULL, err: File::NULL) || raise("#{program} failed")
  end
end

class PostgresTest < Minitest::Test
  # Runs a script with a connection in `db`, and returns what it printed, the
  # statements recorded, with their rows, and the work there was, each time it
  # changed.
  def queries(script)
    skip TestPostgres.missing if TestPostgres.missing
    script = "require 'pg'\ndb = PG.connect(ENV['DATABASE_URL'])\n#{script}\nSpulProbe.declare('end').call"
    peer = nil
    out = FakeDaemon.run(script, env: { "DATABASE_URL" => TestPostgres.url }) do |_, connected|
      peer = connected
      peer.wait_for("end") { |m| m["items"]&.any? { |i| i["id"] == "end" } }
    end
    bodies = peer.messages.filter_map { |m| m["body"] }
    assert(bodies.all? { |b| b["kind"] == "query" && b["database"] == "postgres" && b["duration_ms"] >= 0 })
    ended = peer.messages.reverse.find { |m| m["items"]&.any? { |i| i["id"] == "end" } }
    assert_equal ["end"], ended["items"].map { |i| i["id"] }, "no query is work any more"
    items = peer.messages.filter_map { |m| m["items"]&.map { |i| i["id"] } }
    [out, bodies.map { |b| b.values_at("statement", "rows") }, items]
  end

  def test_records_each_way_to_run_a_query_once
    out, seen = queries(<<~'RUBY')
      db.exec("CREATE TEMP TABLE items (id int,\n  name text)")
      p db.exec_params("INSERT INTO items VALUES ($1, 'a  b'), (2, $2)", [1, "x"]).cmd_tuples
      db.async_exec("UPDATE items SET name = name")
      db.sync_exec("SELECT 1")
      db.query("SELECT 2")
      db.prepare("one", "SELECT *\nFROM items WHERE id = $1")
      p db.exec_prepared("one", [2]).to_a
      p db.exec("SELECT 3 AS n") { |result| $kept = result; result[0]["n"] }, $kept.cleared?
      db.transaction { |tx| tx.exec("SELECT 4") }
      db.exec(";")
    RUBY
    assert_equal ["2", '[{"id"=>"2", "name"=>"x"}]', '"3"', "true"], out.gsub(" => ", "=>").lines(chomp: true)
    assert_equal [
      ["CREATE TEMP TABLE items (id int, name text)", 0], ["INSERT INTO items VALUES ($1, 'a  b'), (2, $2)", 2],
      ["UPDATE items SET name = name", 2], ["SELECT 1", 1], ["SELECT 2", 1], ["SELECT * FROM items WHERE id = $1", 1],
      ["SELECT 3 AS n", 1], ["BEGIN", 0], ["SELECT 4", 1], ["COMMIT", 0]
    ], seen
  end

  # As rack-mini-profiler and others do.
  def test_a_library_may_wrap_a_query_by_an_alias
    out, seen = queries(<<~'RUBY')
      class PG::Connection
        alias_method :exec_before, :exec
        def exec(...) = exec_before(...)
      end
      p db.exec("SELECT 1 AS one").ntuples
    RUBY
    assert_equal ["1\n", [["SELECT 1 AS one", 1]]], [out, seen]
  end

  def test_a_query_that_fails_is_over_and_not_recorded
    out, seen = queries("begin; db.exec('SELECT nope'); rescue PG::UndefinedColumn => e; puts e.class; end")
    assert_equal ["PG::UndefinedColumn\n", []], [out, seen]
  end

  def test_a_query_that_is_interrupted_is_over
    out, = queries(<<~RUBY)
      require "timeout"
      # On a connection that is not in the middle of an answer after it.
      10.times do
        Timeout.timeout(0.01) { loop { db.exec("SELECT 1") } }
      rescue Timeout::Error, PG::Error
        db.reset
      end
      puts "done"
    RUBY
    assert_equal "done\n", out
  end

  # Whatever a service asks before its connection is open is still to come.
  def test_opening_a_connection_is_work_until_it_is_open_or_fails
    # A server that takes the connection and says nothing.
    silent = TCPServer.new("127.0.0.1", 0)
    script = <<~RUBY
      require "pg"
      at = "host=127.0.0.1 port=#{silent.addr[1]} dbname=shop"
      [-> { PG.connect(at) }, -> { PG::Connection.new(at) { } }, -> { PG::Connection.sync_connect(at) }].each do |connect|
        connect.call
      rescue PG::Error
        puts "failed"
      end
      SpulProbe.declare("end").call
    RUBY
    FakeDaemon.run(script) do |daemon, peer|
      last = nil
      3.times do
        client = silent.accept
        last = peer.wait_for("the connection", after: last) { |m| m["items"] == [{ "kind" => "message", "id" => "connect shop" }] }
        client.close
        assert_equal "failed", daemon.line
        last = peer.wait_for("its end", after: last) { |m| m["items"] == [] }
      end
    end
  ensure
    silent&.close
  end

  def test_what_is_done_with_an_open_connection_is_not_opening_it
    out, = queries(<<~RUBY)
      open = -> { SpulProbe::Service.current.work.items.map { |i| i[:id] } }
      p open.call, PG.connect(ENV["DATABASE_URL"]) { |one| $one = one; open.call }, $one.finished?
      db.reset
      p open.call, PG.connect(ENV["DATABASE_URL"]).db
      begin
        PG.connect("nonsense=1")
      rescue PG::Error, ArgumentError
        puts "refused"
      end
    RUBY
    assert_equal ["[]", "[]", "true", "[]", '"postgres"', "refused"], out.lines(chomp: true)
  end

  def test_a_connection_that_was_finished_can_connect_again
    out, = queries("db.finish; p db.reset.db")
    assert_equal "\"postgres\"\n", out
  end

  # As a library that adds an option of its own does.
  def test_connects_with_the_arguments_it_was_given
    out, = queries(<<~RUBY)
      class << PG::Connection
        alias_method :open_before, :open
        def open(**options, &block) = open_before(**options, &block)
      end
      at = db.conninfo_hash.compact.slice(:host, :port, :user, :dbname)
      p PG::Connection.open(**at).db, PG::Connection.open(**at) { |one| one.db.upcase }
    RUBY
    assert_equal "\"postgres\"\n\"POSTGRES\"\n", out
  end

  def test_names_the_database_a_connection_is_to_and_nothing_else
    named = ->(*args, **options) { SpulProbe::Postgres.named(args, options) }
    assert_equal %w[shop] * 5, [
      named.call(dbname: "shop", password: "secret"), named.call({ "dbname" => "shop" }), named.call("host=a dbname=shop user=b"),
      named.call("postgres://app:secret@db:5432/shop?sslmode=require"), named.call("postgresql:///shop")
    ]
    # Passwords with a character that ends one in a URL, and what older
    # libraries take in place of a name.
    [
      "postgres://app:hun/ter2@127.0.0.1:1/shop", "postgres://app:hun/ter?2@127.0.0.1:1/shop", "postgres://app:12/ter?2@db/shop",
      "password='a dbname=b'", "postgres://db", "db", nil
    ].each { |text| assert_nil named.call(text), text }
    assert_nil named.call(dbname: "postgres://app:secret@db/shop")
    assert_nil named.call
  end

  def test_connecting_again_is_work
    _, _, items = queries("db.reset")
    assert_equal 2, items.count(["connect postgres"])
  end

  def test_active_records_own_queries_are_left_out
    out, seen, items = queries(<<~RUBY)
      db.exec("CREATE TABLE IF NOT EXISTS mugs (id serial PRIMARY KEY, name text)")
      require "active_record"
      ActiveRecord::Base.establish_connection(ENV["DATABASE_URL"])
      class Mug < ActiveRecord::Base; end
      # Two connections, so what each sets up would be seen twice.
      2.times.map { Thread.new { Mug.where(name: "x").to_a } }.each(&:join)
      Mug.transaction { Mug.create!(name: "Enamel") }
      puts Mug.count
    RUBY
    assert_equal "1\n", out
    seen.shift
    select = ['SELECT "mugs".* FROM "mugs" WHERE "mugs"."name" = $1', 0]
    assert_equal [
      select, select, ["BEGIN", 0], ['INSERT INTO "mugs" ("name") VALUES ($1) RETURNING "id"', 1], ["COMMIT", 0],
      ['SELECT COUNT(*) FROM "mugs"', 1]
    ], seen
    assert(items.flatten.any? { |id| id.include?("pg_attribute") }, "they are work, as the application waits for them")
  end

  def test_keeps_a_statement_as_it_was_sent_but_for_whitespace
    assert_equal %q(SELECT 'it''s  a' AS "two  words", $1), SpulProbe::Postgres.statement(%( SELECT  'it''s  a'\n AS\t"two  words",\r\n $1 ))
  end
end
