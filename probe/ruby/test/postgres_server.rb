# frozen_string_literal: true

require "fileutils"
require "minitest/autorun"
require "socket"
require "tmpdir"

# A Postgres server for the tests that need one, stopped when they are done.
module PostgresServer
  module_function

  # Its URL, or nil with why there is none in `missing`.
  def url = @url ||= missing ? nil : start

  # The URL of a new database on it.
  def database(name)
    require "pg"
    PG.connect(url) { |db| db.exec("DROP DATABASE IF EXISTS #{name} WITH (FORCE)") && db.exec("CREATE DATABASE #{name}") }
    url.sub(%r{/postgres\z}, "/#{name}")
  end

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
