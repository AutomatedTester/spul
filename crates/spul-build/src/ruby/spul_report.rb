# frozen_string_literal: true

# Writes down each Minitest or RSpec case as it ends, for Spul to read: a
# line of JSON in the directory SPUL_RUBY_REPORT names. Spul loads it with
# RUBYOPT, so that a project's own command runs its tests and the project
# needs no reporter gem. Every Ruby process the command starts loads it, and
# most run no tests, so it requires nothing until one does: a library loaded
# before Bundler is set up could be the wrong version of it.
module SpulReport
  DIR = ENV["SPUL_RUBY_REPORT"]
  # A pattern for the names of the only tests to run, if not all are.
  PICK = ENV["SPUL_RUBY_PICK"]
  # The only files whose Minitest tests are to run, a line each.
  FILES = ENV["SPUL_RUBY_FILES"]

  class << self
    # Says that a framework Spul can read runs, even if it has no tests. What
    # its tests start from here on is theirs, and is not reported.
    def started(framework)
      leave_environment
      write("ran" => framework)
    end

    # Says that it got to its end.
    def finished(framework)
      write("finished" => framework)
    end

    def write(line)
      require "json"
      line = line.each_with_object({}) { |(k, v), all| all[k] = v.is_a?(String) ? utf8(v) : v }
      # A file for each process: a Rakefile can run several.
      File.open(File.join(DIR, "#{Process.pid}.jsonl"), "a") { |f| f.puts(JSON.generate(line)) }
    end

    def one_line(text)
      utf8(text.to_s).gsub(/\e\[[\d;]*m/, "").strip.gsub(/\s*\n\s*/, " ")
    end

    private
      def utf8(text)
        text.dup.force_encoding("UTF-8").scrub
      end

      def leave_environment
        ENV.delete("SPUL_RUBY_REPORT")
        ENV.delete("SPUL_RUBY_PICK")
        ENV.delete("SPUL_RUBY_FILES")
        give("RUBYOPT", ENV["RUBYOPT"].to_s.split.reject { |word| word.include?("spul_report") }.join(" "))
        dirs = ENV["RUBYLIB"].to_s.split(File::PATH_SEPARATOR)
        give("RUBYLIB", dirs.reject { |dir| dir == DIR }.join(File::PATH_SEPARATOR))
        give("SPEC_OPTS", ENV["SPUL_SPEC_OPTS"].to_s)
        ENV.delete("SPUL_SPEC_OPTS")
      end

      def give(name, value)
        value.empty? ? ENV.delete(name) : ENV[name] = value
      end
  end

  # Stands beside Minitest's own reporters.
  class MinitestReporter
    def start; end

    def prerecord(_klass, _name); end

    def passed?
      true
    end

    def report
      SpulReport.finished("minitest")
    end

    def record(result)
      # Before Minitest 5.11 the test itself is what is recorded.
      klass = result.respond_to?(:klass) ? result.klass : result.class.name
      outcome =
        if result.passed? then "pass"
        elsif result.skipped? then "skipped"
        else "fail"
        end
      SpulReport.write(
        "name" => "#{klass}##{result.name}",
        "outcome" => outcome,
        "reason" => (reason(result.failure) if result.failure)
      )
    end

    private
      def reason(failure)
        error = failure.respond_to?(:error) ? failure.error : failure
        said = SpulReport.one_line(error.message)
        # An assertion says all there is; an error is known by its class.
        error.is_a?(Minitest::Assertion) ? said : "#{error.class}: #{said}"
      end
  end

  # Minitest makes its reporters just before it calls this, in every version
  # from 5 on, plugins or none.
  module Joined
    def init_plugins(options)
      super
      SpulReport.started("minitest")
      reporter << MinitestReporter.new
      # Minitest 6 has another name for it.
      options[:filter] = options[:include] = "/#{PICK}/" if PICK
      keep_files(FILES.split("\n").map { |f| File.realpath(f) }) if FILES
    end

    def keep_files(files)
      Minitest::Runnable.runnables.select! do |klass|
        tests = klass.instance_methods(false).grep(/\Atest_/)
        tests.any? do |test|
          file = klass.instance_method(test).source_location&.first
          file && File.exist?(file) && files.include?(File.realpath(file))
        end
      end
    end
  end

  # Tells when Minitest is there: nothing is loaded yet when this file is.
  module Watch
    def const_added(name)
      super
      Minitest.singleton_class.prepend(Joined) if name == :Minitest && equal?(Object)
    end
  end

  def self.watch
    if Module.private_method_defined?(:const_added)
      Object.singleton_class.prepend(Watch)
    else
      # Ruby 3.1 and before.
      TracePoint.new(:class) do |at|
        next unless at.self.is_a?(Module) && at.self.name == "Minitest"

        at.disable if at.respond_to?(:disable)
        at.self.singleton_class.prepend(Joined)
      end.enable
    end
  end
end

SpulReport.watch if SpulReport::DIR
