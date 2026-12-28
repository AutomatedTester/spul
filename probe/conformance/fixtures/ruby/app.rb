# frozen_string_literal: true

# The conformance fixture in Ruby: a Rack application on Puma, with the gems
# of the Ruby probe's Gemfile. See fixtures/README.md for what each path
# answers.

ENV["BUNDLE_GEMFILE"] = File.expand_path("../../../ruby/Gemfile", __dir__)
require "bundler/setup"
require "connection_pool"
require "json"
require "net/http"
require "pg"
require "puma"
require "puma/server"
require "uri"

DECLARED = {}
DATABASE = ConnectionPool.new(size: 5) { PG.connect(ENV.fetch("DATABASE_URL")) }

def call(target, via)
  url = URI(target)
  get = ->(http) { http.request(Net::HTTP::Get.new(url)).body }
  case via
  when "http" then Net::HTTP.start(url.host, url.port, use_ssl: url.scheme == "https", &get)
  # Uses no proxy, and trusts no certificates but its own.
  when "own" then Net::HTTP.start(url.host, url.port, nil, use_ssl: url.scheme == "https", ca_file: ENV.fetch("OTHER_CA"), &get)
  else Net::HTTP.get(url)
  end
end

def queue_job(id, seconds, fail, cancel)
  job = defined?(SpulProbe) ? SpulProbe.job("jobs", "send-receipt", id) : nil
  work = -> { raise "boom" if fail }
  job&.queued
  Thread.new do
    sleep seconds
    next job&.cancelled if cancel

    job ? job.run(&work) : work.call
  rescue RuntimeError
    nil
  end
end

def query
  DATABASE.with do |db|
    selected = db.exec_params(<<~SQL, [1])
      SELECT id, name
        FROM items
       WHERE id > $1
    SQL
    updated = db.exec_params(<<~SQL, [2])
      UPDATE items
         SET name = name
       WHERE id <= $1
    SQL
    JSON.generate(selected: selected.ntuples, updated: updated.cmd_tuples)
  end
end

app = lambda do |env|
  params = URI.decode_www_form(env["QUERY_STRING"].to_s).to_h
  body =
    case env["PATH_INFO"]
    when "/hello" then "hello"
    when "/pid" then Process.pid.to_s
    when "/status" then next [params["code"].to_i, {}, ["status"]]
    when "/later"
      sleep(params["ms"].to_i / 1000.0)
      "later #{params["ms"]}"
    when "/now"
      JSON.generate(now: Time.now.to_f * 1000, monotonic: Process.clock_gettime(Process::CLOCK_MONOTONIC, :float_millisecond))
    when "/random" then JSON.generate(random: rand)
    when "/call"
      # A POST has the URL in its body, so the call starts after it is read.
      call(env["REQUEST_METHOD"] == "POST" ? env["rack.input"].read : params["url"], params["via"])
    when "/connect"
      begin
        TCPSocket.new(params["host"], params["port"].to_i).close
        "connected"
      rescue SystemCallError, SocketError => e
        next [502, {}, [e.message]]
      end
    when "/declare"
      DECLARED[params["id"]] = SpulProbe.declare(params["id"]) if defined?(SpulProbe)
      "declared"
    when "/end"
      DECLARED.delete(params["id"])&.call
      "ended"
    when "/job"
      queue_job(params["id"], params["ms"].to_i / 1000.0, params["fail"], params["cancel"])
      next [202, {}, ["queued"]]
    when "/query" then query
    when "/sleep"
      DATABASE.with { |db| db.exec_params("SELECT pg_sleep($1)", [params["s"]]) }
      "slept"
    else next [404, {}, ["not found"]]
    end
  [200, {}, [body]]
end

server = Puma::Server.new(app)
port = server.add_tcp_listener("127.0.0.1", ENV.fetch("PORT", "0").to_i).addr[1]
serving = server.run
puts "listening #{port}"
$stdout.flush
serving.join
