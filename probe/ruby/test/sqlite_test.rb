# frozen_string_literal: true

require "minitest/autorun"
require "tmpdir"
require_relative "fake_daemon"

# The conformance suite has what is recorded of SQLite and the time it tells;
# these are the ways that only the sqlite3 gem and Active Record have.
class SqliteTest < Minitest::Test
  # Runs a script with a connection in `db`, and returns what it printed and
  # the statements recorded, with their rows.
  def queries(script, connect: "db = SQLite3::Database.new(PATH)")
    Dir.mktmpdir do |dir|
      script = "require 'sqlite3'\nPATH = '#{dir}/shop.sqlite3'\n#{connect}\n#{script}\nSpulProbe.declare('end').call"
      peer = nil
      out = FakeDaemon.run(script, clock: "virtual", seed: 0) do |_, connected|
        peer = connected
        peer.wait_for("end") { |m| m["items"]&.any? { |i| i["id"] == "end" } }
      end
      assert_empty(peer.messages.select { |m| m["type"] == "escaped" })
      bodies = peer.messages.filter_map { |m| m["body"] }
      assert(bodies.all? { |b| b["kind"] == "query" && b["database"] == "#{File.realpath(dir)}/shop.sqlite3" })
      [out, bodies.map { |b| b.values_at("statement", "rows") }]
    end
  end

  def test_records_each_way_to_run_a_query_once
    _, seen = queries(<<~'RUBY')
      db.execute("CREATE TABLE items (id int,\n  name text)")
      db.execute("INSERT INTO items VALUES (?, 'a  b'), (2, ?)", [1, "x"])
      db.execute2("SELECT 1")
      db.query("SELECT 2 UNION SELECT 3") { |rows| rows.next }
      db.get_first_value("SELECT 4")
      db.execute("SELECT 5") { |row| db.execute("SELECT 6") }
      one = db.prepare("SELECT * FROM items WHERE id = ?")
      2.times { |i| one.execute(i + 1).to_a }
      one.close
      db.execute_batch("INSERT INTO items VALUES (3, ''); SELECT 7;")
      db.execute_batch2("DELETE FROM items; SELECT 8;")
      db.execute("PRAGMA user_version")
    RUBY
    one = ["SELECT * FROM items WHERE id = ?", 1]
    assert_equal [
      ["CREATE TABLE items (id int, name text)", 0], ["INSERT INTO items VALUES (?, 'a  b'), (2, ?)", 2],
      ["SELECT 1", 1], ["SELECT 2 UNION SELECT 3", 1], ["SELECT 4", 1], ["SELECT 6", 1], ["SELECT 5", 1], one, one,
      ["INSERT INTO items VALUES (3, ''); SELECT 7;", 0], ["DELETE FROM items; SELECT 8;", 0]
    ], seen
  end

  def test_rows_taken_by_hand_are_recorded_before_what_is_asked_next
    _, seen = queries(<<~'RUBY')
      rows = db.query("SELECT 1 UNION SELECT 2 UNION SELECT 3")
      rows.next
      db.execute("SELECT 4")
      rows.next
      db.query("SELECT 5 UNION SELECT 6").each { db.execute("SELECT 7") }
      open = db.prepare("SELECT 8 UNION SELECT 9")
      open.step
      db.close
    RUBY
    assert_equal [
      ["SELECT 1 UNION SELECT 2 UNION SELECT 3", 1], ["SELECT 4", 1], ["SELECT 7", 1], ["SELECT 7", 1],
      ["SELECT 5 UNION SELECT 6", 2], ["SELECT 8 UNION SELECT 9", 1]
    ], seen
  end

  def test_text_in_another_encoding_is_asked_and_recorded
    out, seen = queries(<<~'RUBY')
      asked = "SELECT '\u00e9'"
      p [asked.encode("UTF-16LE"), asked].map { |sql| db.execute(sql) == [["\u00e9"]] }
    RUBY
    assert_equal "[true, true]\n", out
    assert_equal [["SELECT 'é'", 1]] * 2, seen
  end

  def test_a_statement_that_is_tried_again_is_recorded
    _, seen = queries(<<~'RUBY')
      db.execute("CREATE TABLE a (b)")
      other = SQLite3::Database.new(PATH)
      other.execute("BEGIN IMMEDIATE")
      add = db.prepare("INSERT INTO a VALUES (1)")
      begin
        add.step
      rescue SQLite3::BusyException
        other.execute("ROLLBACK")
        add.step
      end
      add.close
    RUBY
    assert_equal ["INSERT INTO a VALUES (1)", 1], seen.last
  end

  def test_one_that_fails_after_some_rows_is_not_recorded
    _, seen = queries(<<~'RUBY')
      rows = db.prepare("SELECT abs(value) FROM json_each('[1, -9223372036854775808]')")
      rows.step
      begin
        rows.step
      rescue SQLite3::Exception
        db.execute("SELECT 1")
      end
    RUBY
    assert_equal [["SELECT 1", 1]], seen
  end

  def test_a_connection_can_close_while_its_rows_are_read
    _, seen = queries(<<~'RUBY')
      rows = db.prepare("SELECT 1 UNION SELECT 2")
      rows.each { db.close; break }
      rows.close
    RUBY
    assert_equal [["SELECT 1 UNION SELECT 2", 1]], seen
  end

  def test_a_script_has_the_time_after_it_turns_trust_in_the_schema_off
    out, = queries(<<~'RUBY')
      db.execute_batch("CREATE TABLE a (b, at DEFAULT CURRENT_TIMESTAMP); PRAGMA trusted_schema = OFF; INSERT INTO a (b) VALUES (1);")
      puts db.get_first_value("SELECT at FROM a")
    RUBY
    assert_equal "2000-01-01 00:00:00\n", out
  end

  def test_a_connection_has_the_time_in_the_block_that_opens_it
    out, = queries("SQLite3::Database.new(PATH) { |db| puts db.get_first_value(\"SELECT datetime('now')\") }", connect: "")
    assert_equal "2000-01-01 00:00:00\n", out
  end

  def test_each_thread_has_the_time
    out, = queries(<<~'RUBY')
      now = -> { SQLite3::Database.new(PATH, readonly: true).get_first_value("SELECT datetime('now')") }
      db.execute("CREATE TABLE a (b)")
      db.close
      puts now.call, Thread.new(&now).value
    RUBY
    assert_equal ["2000-01-01 00:00:00\n"] * 2, out.lines
  end

  # How many of these there are depends on how many connections its pool opened.
  def test_active_records_own_queries_are_not_recorded
    _, seen = queries(<<~'RUBY', connect: "require 'active_record'")
      ActiveRecord::Base.establish_connection(adapter: "sqlite3", database: PATH)
      ActiveRecord::Schema.verbose = false
      ActiveRecord::Base.connection.create_table(:items) { |t| t.string :name; t.timestamps }
      class Item < ActiveRecord::Base; end
      Item.create!(name: "x")
      Item.where(name: "x").to_a
      Item.update_all(name: "y")
    RUBY
    kinds = seen.map { |statement, rows| [statement[/\A\w+/], rows] }
    assert_equal [["CREATE", 0], ["BEGIN", 0], ["INSERT", 1], ["COMMIT", 0], ["SELECT", 1], ["UPDATE", 1]], kinds
  end
end
