# frozen_string_literal: true

# The shop of shop.mjs on one of Ruby's drivers, or on Active Record with one,
# which is its argument: mysql2, trilogy, activerecord-mysql2 or
# activerecord-trilogy.

ENV["BUNDLE_GEMFILE"] = File.expand_path("../../../ruby/Gemfile", __dir__)
ENV["BUNDLE_WITH"] = "mysql"
require "bundler/setup"
require "json"
require "puma"
require "puma/server"
require "uri"

URL = URI(ENV.fetch("DATABASE_URL"))
DATABASE = URL.path.delete_prefix("/")
OPTIONS = { host: URL.host, port: URL.port, username: URL.user }.freeze
NOW = "SELECT DATE_FORMAT(NOW(3), '%Y-%m-%d %H:%i:%s.%f') AS now"

# A client of the application's own, which takes less than mysql2's.
def narrow_client
  @narrow_client ||= Class.new(Mysql2::Client) { def query(sql) = super(sql) }
end

# A connection of mysql2's.
class OnMysql2
  ERROR = -> { Mysql2::Error }

  def initialize(**more) = @conn = Mysql2::Client.new({ **OPTIONS, database: DATABASE, **more })

  def query(sql)
    rows = @conn.query(sql)
    rows ? rows.to_a : @conn.affected_rows
  end

  def execute(sql, values)
    statement = @conn.prepare(sql)
    rows = statement.execute(*values)
    rows ? rows.to_a : statement.affected_rows
  end

  def stream(sql) = @conn.query(sql, stream: true, cache_rows: false).map { |row| row["n"] }
  def select_db(name) = @conn.select_db(name)
  def close = @conn.close
end

# One of trilogy's, which prepares nothing.
class OnTrilogy
  ERROR = -> { Trilogy::Error }

  def initialize(**more) = @conn = Trilogy.new({ **OPTIONS, database: DATABASE, **more })

  def query(sql)
    result = @conn.query(sql)
    result.fields.empty? ? result.affected_rows : result.each_hash.to_a
  end

  def execute(sql, values)
    query(sql.gsub("?") { "'#{@conn.escape(values.shift)}'" })
  end

  def select_db(name) = @conn.select_db(name)
  def change_db(name) = @conn.change_db(name)

  # How many rows it finds when it is to give them all in one list, and where.
  def flat(sql) = @conn.query_with_flags(sql, @conn.query_flags | Trilogy::QUERY_FLAGS_FLATTEN_ROWS).rows
  def host = @conn.connected_host
  def close = @conn.close
end

# One of Active Record's pool.
class OnActiveRecord
  ERROR = -> { ActiveRecord::StatementInvalid }

  def initialize(**) = @conn = ActiveRecord::Base.connection_pool.checkout

  def query(sql)
    result = @conn.exec_query(sql)
    result.columns.empty? ? result.affected_rows : result.to_a
  end

  def close = ActiveRecord::Base.connection_pool.checkin(@conn)
end

kind = ARGV.fetch(0)
driver = kind.delete_prefix("activerecord-")
require driver
KIND =
  if kind == driver
    { "mysql2" => OnMysql2, "trilogy" => OnTrilogy }.fetch(driver)
  else
    require "active_record"
    ActiveRecord::Base.establish_connection(adapter: driver, database: DATABASE, pool: 5, **OPTIONS)
    OnActiveRecord
  end

def on_one(**more)
  conn = KIND.new(**more)
  yield conn
ensure
  conn&.close
end

# What an order is, to Active Record.
def orders_of_active_record
  @orders_of_active_record ||= Class.new(ActiveRecord::Base) { self.table_name = "orders" }
end

KEPT = {}
ROUTES = {
  "/orders" => lambda do |body|
    on_one do |conn|
      changed = conn.execute("INSERT INTO  orders (item, card)\n  VALUES (?, ?)", [body["item"], body["card"]])
      { affectedRows: changed, rows: conn.execute("SELECT item FROM orders WHERE item = ? AND 'a  b' <> \"c  \\\"  d\"", [body["item"]]) }
    end
  end,
  "/none" => ->(_) { on_one { |conn| conn.query("UPDATE orders SET item = 'x' WHERE item = 'nobody'") } },
  "/wrong" => lambda do |_|
    on_one { |conn| conn.query("SELECT * FROM nowhere") }
  rescue KIND::ERROR.call => e
    e.message.include?("doesn't exist") ? "ER_NO_SUCH_TABLE" : e.message
  end,
  "/now" => lambda do |_|
    on_one do |conn|
      times = Array.new(2) { conn.query(NOW)[0]["now"] }
      conn.query("INSERT INTO orders (item) VALUES ('clock')")
      times + [conn.query("SELECT DATE_FORMAT(MAX(at), '%Y-%m-%d %H:%i:%s.%f') AS at FROM orders")[0]["at"]]
    end
  end,
  "/counted" => lambda do |_|
    on_one do |conn|
      conn.query("INSERT INTO orders (item) VALUES ('a'), ('b'), ('c')")
      conn.query("SELECT ROW_COUNT() AS n")[0]["n"]
    end
  end,
  "/later" => lambda do |body|
    Thread.new do
      sleep(body["ms"] / 1000.0)
      on_one { |conn| conn.query("INSERT INTO orders (item) VALUES ('later')") }
    end
    nil
  end,
  "/ats" => ->(_) { on_one { |conn| conn.query("SELECT item, DATE_FORMAT(at, '%Y-%m-%d %H:%i:%s.%f') AS at FROM orders ORDER BY id") } },
  "/many" => ->(body) { body["n"].times { |i| on_one { |conn| conn.query("SELECT #{i} AS i") } } },
  "/slow" => lambda do |_|
    on_one { |conn| conn.query("SELECT SLEEP(0.3)") }
    nil
  end,
  "/database" => lambda do |body|
    on_one do |conn|
      conn.query("USE #{body["to"]}")
      conn.query("SELECT 1")
      begin
        conn.query("USE shop_of_no_one")
      rescue KIND::ERROR.call
        nil
      end
      conn.query("SELECT 2")
      next unless body["back"]

      conn.select_db(DATABASE)
      conn.query("SELECT 3")
    end
    nil
  end,
  "/long" => ->(body) { on_one { |conn| conn.query("SELECT LENGTH('#{"a" * body["length"]}') AS n")[0]["n"] } },
  "/killed" => lambda do |_|
    on_one do |conn|
      id = conn.query("SELECT CONNECTION_ID() AS id")[0]["id"]
      Thread.new do
        on_one do |other|
          other.query("SELECT SLEEP(0.2)")
          other.query("KILL #{id}")
        end
      end
      conn.query("SELECT SLEEP(20)")
      "slept"
    rescue KIND::ERROR.call
      "gone"
    end
  end,
  # Opened again by mysql2 itself.
  "/anew" => lambda do |_|
    on_one(reconnect: true) do |conn|
      id = conn.query("SELECT CONNECTION_ID() AS id")[0]["id"]
      on_one do |other|
        other.query("KILL #{id}")
        other.query("SELECT SLEEP(0.1)")
      end
      conn.query("SELECT 1")
      conn.query(NOW)[0]["now"]
    end
  end,
  "/refused" => lambda do |_|
    on_one(port: 1) { "connected" }
  rescue KIND::ERROR.call => e
    /refused|Can't connect/.match?(e.message) ? "ECONNREFUSED" : e.message
  end,
  "/stream" => ->(_) { on_one { |conn| conn.stream("SELECT 1 AS n UNION SELECT 2") } },
  "/idle" => lambda do |body|
    if body["then"] == "kill"
      KEPT[:conn] = KIND.new
      id = KEPT[:conn].query("SELECT CONNECTION_ID() AS id")[0]["id"]
      on_one do |other|
        other.query("KILL #{id}")
        other.query("SELECT SLEEP(0.1)")
      end
      next
    end
    KEPT[:conn].query("SELECT 1")
  rescue KIND::ERROR.call => e
    "#{e.class} #{e.message}"
  end,
  "/options" => lambda do |body|
    File.write(body["file"], "[client]\ndatabase=#{DATABASE}\n")
    found = narrow_client.new({ **OPTIONS, default_file: body["file"], default_group: "client" })
    found.query("SELECT 1")
    found.close
    on_one(database: nil) { |conn| conn.query("SELECT 2") }
    nil
  end,
  # Prepared once, by such a client, and run twice.
  "/prepared" => lambda do |_|
    KEPT[:prepared] ||= narrow_client.new({ **OPTIONS, database: DATABASE }).prepare("#{NOW}, ? AS n")
    KEPT[:prepared].execute(1).first["now"]
  end,
  "/async" => lambda do |_|
    client = Mysql2::Client.new({ **OPTIONS, database: DATABASE })
    client.query(NOW, async: true)
    client.async_result.first["now"]
  ensure
    client&.close
  end,
  "/utf16" => ->(_) { on_one { |conn| conn.query("SELECT 'é' AS e".encode("UTF-16LE"))[0]["e"] } },
  "/flat" => lambda do |_|
    on_one do |conn|
      conn.host
      conn.change_db("information_schema")
      conn.flat("SELECT 1, 2, 3 UNION SELECT 4, 5, 6")
    end
  end,
  "/models" => lambda do |_|
    order = orders_of_active_record
    order.transaction do
      order.create!(item: "cup")
      order.where(item: "cup").update_all(card: "4111")
    end
    order.where(item: "cup").pluck(:card)
  end,
}.freeze

app = lambda do |env|
  answer = ROUTES.fetch(env["PATH_INFO"]).call(JSON.parse(env["rack.input"].read))
  [200, { "content-type" => "application/json" }, [JSON.generate(answer)]]
rescue StandardError => e
  puts("Error in #{env["PATH_INFO"]}: #{e.full_message(highlight: false)}")
  [500, {}, [JSON.generate(error: e.message)]]
end

server = Puma::Server.new(app)
port = server.add_tcp_listener("127.0.0.1", ENV.fetch("PORT", "0").to_i).addr[1]
serving = server.run
puts "listening #{port}"
$stdout.flush
serving.join
