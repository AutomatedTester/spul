# How long the conformance fixture takes to listen: ruby start.rb <label>
require "tmpdir"
root = File.expand_path("..", __dir__)
source = File.read("#{root}/probe/conformance/fixtures/ruby/app.rb")
gems = { "all gems" => "#{root}/probe/ruby/Gemfile", "three gems" => "#{root}/trial/small/Gemfile" }
probes = { "no probe" => nil, "before 424" => "#{root}/trial/before/probe/ruby/lib", "trunk" => "#{root}/probe/ruby/lib" }
now = -> { Process.clock_gettime(Process::CLOCK_MONOTONIC) }
rounds = Integer(ENV.fetch("ROUNDS", "10"))
took = Hash.new { |h, k| h[k] = [] }
dir = Dir.mktmpdir
gems.each { |name, file| File.write("#{dir}/#{name}.rb", source.sub(/^ENV\["BUNDLE_GEMFILE"\].*$/, %(ENV["BUNDLE_GEMFILE"] = #{file.dump}))) }
rounds.times do
  gems.each_key do |name|
    probes.each do |probe, lib|
      t = now.call
      io = IO.popen([{ "PORT" => "0", "RUBYOPT" => nil, "BUNDLE_GEMFILE" => nil }, RbConfig.ruby, *(lib ? ["-I", lib, "-rspul_probe"] : []), "#{dir}/#{name}.rb"])
      io.gets or abort "did not start"
      took[[name, probe]] << now.call - t
      Process.kill(:KILL, io.pid)
      io.close
    end
  end
end
took.each { |key, all| all.sort!; puts "MEASURED %s | %-10s | %-10s | median %.2f s | longest %.2f s" % [ARGV[0], *key, all[all.size / 2], all.last] }
