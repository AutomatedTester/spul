# frozen_string_literal: true

# The notes of app.mjs in Ruby, through the library that STORE names. It knows
# nothing of Spul.

ENV["BUNDLE_GEMFILE"] = File.expand_path("../../../ruby/Gemfile", __dir__)
require "bundler/setup"
require "json"
require "puma"
require "puma/server"
require "sqlite3"

# Rails takes what is in DATABASE_URL for a URL, which no path on Windows is.
PATH = ENV.delete("DATABASE_URL")
READ = "SELECT value FROM json_each('[1, 2, 3]')"

# Through the gem itself.
class Plain
  def initialize(path)
    @path = path
    @db = SQLite3::Database.new(path, results_as_hash: true)
    @db.execute("PRAGMA journal_mode = WAL")
  end

  def all(sql, *values) = @db.execute(sql, values)
  def run(sql, *values) = @db.execute(sql, values)
  def script(sql) = @db.execute_batch(sql)

  def some(sql, count)
    @db.prepare(sql) do |statement|
      taken = []
      while taken.size < count && (row = statement.step)
        taken << row.first
      end
      taken
    end
  end

  def together(*statements)
    ["BEGIN", *statements, "COMMIT"].each { |sql| @db.execute(sql) }
  end

  def one(sql) = @db.prepare(sql) { |statement| statement.step.first }
  def define(name, &function) = @db.define_function(name, &function)

  class Notes < SQLite3::Database
    def initialize(path)
      super(path, { results_as_hash: true })
      execute("INSERT INTO notes (text) VALUES ('opened')")
    end
  end

  def another
    db = Notes.new(@path)
    db.execute("SELECT text, at FROM notes")
  ensure
    db.close
  end
end

# Through Rails' models' own connection.
class Records
  def initialize(path)
    require "active_record"
    ActiveRecord::Base.establish_connection(adapter: "sqlite3", database: path)
  end

  def ask(&) = ActiveRecord::Base.connection_pool.with_connection(&)
  def all(sql, *values) = ask { |db| db.exec_query(sql, "SQL", values).to_a }
  def run(sql, *values) = ask { |db| db.exec_query(sql, "SQL", values) }
  def script(sql) = ask { |db| db.raw_connection.execute_batch(sql) }
end

STORE = { "Ruby's sqlite3" => Plain, "Active Record" => Records }.fetch(ENV.fetch("STORE")).new(PATH)
STORE.script(<<~SQL)
  CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY, text TEXT NOT NULL, at TEXT DEFAULT CURRENT_TIMESTAMP);
  CREATE TABLE IF NOT EXISTS log (note INTEGER, at INTEGER);
  CREATE TRIGGER IF NOT EXISTS logged AFTER INSERT ON notes BEGIN
    INSERT INTO log VALUES (new.id, unixepoch('now'));
  END;
SQL

ROUTES = {
  "/notes" => lambda do |body|
    STORE.run("INSERT INTO notes (text)\n  VALUES (?)", body["text"])
    STORE.all("SELECT n.text, n.at, l.at AS logged FROM notes n JOIN log l ON l.note = n.id")
  end,
  "/times" => lambda do |_|
    STORE.all(<<~SQL)
      SELECT datetime('now') AS now, CURRENT_TIMESTAMP AS stamp, CURRENT_DATE AS day, CURRENT_TIME AS time,
      date('NOW', '+1 day') AS tomorrow, strftime('%s', 'now') AS seconds, typeof(unixepoch()) AS kind,
      unixepoch('now', 'subsec') AS ms, datetime(86400, 'unixepoch') AS given, datetime(NULL) AS none
    SQL
  end,
  "/wrong" => lambda do |_|
    STORE.all("SELECT nope FROM notes")
  rescue StandardError => e
    e.message
  end,
  "/strict" => lambda do |_|
    STORE.script("PRAGMA foreign_keys = ON; DROP TABLE IF EXISTS gone; PRAGMA trusted_schema = OFF")
    STORE.run("INSERT INTO notes (text) VALUES ('strict')")
    STORE.all("SELECT at FROM notes WHERE text = 'strict'")
  end,
  "/together" => lambda do |_|
    STORE.together("INSERT INTO notes (text) VALUES ('a'), ('b')", "UPDATE notes SET text = 'c'")
    STORE.all("SELECT count(*) AS notes FROM notes")
  end,
  "/nested" => lambda do |_|
    STORE.define("notes_now") { STORE.one("SELECT count(*) FROM notes") }
    STORE.all("SELECT notes_now() AS notes")
  end,
  "/some" => ->(body) { STORE.some(READ, body["count"]) },
  "/subsec" => lambda do |_|
    STORE.all("SELECT unixepoch('subsec') AS seconds, datetime('SUBSECOND', '+1 day') AS tomorrow, date(' now') AS none")
  end,
  "/large" => ->(_) { STORE.all("SELECT date(9223372036854775807) AS none") },
  "/null" => ->(_) { STORE.one("SELECT NULL") },
  "/commented" => lambda do |_|
    STORE.run("-- why\n/* and * how */ INSERT INTO notes (text) VALUES ('a')")
    nil
  end,
  "/another" => ->(_) { STORE.another }
}.freeze

app = lambda do |env|
  answer = ROUTES.fetch(env["PATH_INFO"]).call(JSON.parse(env["rack.input"].read))
  [200, { "content-type" => "application/json" }, [JSON.generate(answer)]]
rescue StandardError => e
  [500, {}, [e.full_message(highlight: false)]]
end

server = Puma::Server.new(app, nil, min_threads: 1, max_threads: 1)
port = server.add_tcp_listener("127.0.0.1", ENV.fetch("PORT", "0").to_i).addr[1]
puts "listening #{port}"
$stdout.flush
server.run.join
