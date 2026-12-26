# frozen_string_literal: true

# The conformance fixture in Ruby: a Rack application on Puma, with the gems
# of the Ruby probe's Gemfile. See fixtures/README.md for what each path
# answers.

ENV["BUNDLE_GEMFILE"] = File.expand_path("../../../ruby/Gemfile", __dir__)
require "bundler/setup"
require "json"
require "net/http"
require "puma"
require "puma/server"
require "uri"

DECLARED = {}

def call(target, via)
  url = URI(target)
  return Net::HTTP.get(url) unless via == "http"

  Net::HTTP.start(url.host, url.port) { |http| http.request(Net::HTTP::Get.new(url)).body }
end

def queue_job(id, seconds, fail)
  job = defined?(SpulProbe) ? SpulProbe.job("jobs", "send-receipt", id) : nil
  work = -> { raise "boom" if fail }
  job&.queued
  Thread.new do
    sleep seconds
    job ? job.run(&work) : work.call
  rescue RuntimeError
    nil
  end
end

app = lambda do |env|
  query = URI.decode_www_form(env["QUERY_STRING"].to_s).to_h
  body =
    case env["PATH_INFO"]
    when "/hello" then "hello"
    when "/pid" then Process.pid.to_s
    when "/status" then next [query["code"].to_i, {}, ["status"]]
    when "/later"
      sleep(query["ms"].to_i / 1000.0)
      "later #{query["ms"]}"
    when "/now"
      JSON.generate(now: Time.now.to_f * 1000, monotonic: Process.clock_gettime(Process::CLOCK_MONOTONIC, :float_millisecond))
    when "/random" then JSON.generate(random: rand)
    when "/call"
      # A POST has the URL in its body, so the call starts after it is read.
      call(env["REQUEST_METHOD"] == "POST" ? env["rack.input"].read : query["url"], query["via"])
    when "/declare"
      DECLARED[query["id"]] = SpulProbe.declare(query["id"]) if defined?(SpulProbe)
      "declared"
    when "/end"
      DECLARED.delete(query["id"])&.call
      "ended"
    when "/job"
      queue_job(query["id"], query["ms"].to_i / 1000.0, query["fail"])
      next [202, {}, ["queued"]]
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
