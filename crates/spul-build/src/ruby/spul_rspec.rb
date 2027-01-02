# frozen_string_literal: true

# Writes down each RSpec example as it ends, as spul_report.rb says, which is
# loaded already.
class SpulRspec
  RSpec::Core::Formatters.register self, :stop, :example_started, :example_passed, :example_failed, :example_pending

  # As its `--example` does.
  if SpulReport::PICK
    RSpec.configuration.filter_run_including(full_description: Regexp.new(SpulReport::PICK))
  end

  def initialize(_output)
    SpulReport.started("rspec")
    @running = 0
  end

  # One that calls `exit` has no outcome, and RSpec still gets here.
  def stop(_notification)
    SpulReport.finished("rspec") if @running.zero?
  end

  def example_started(_notification)
    @running += 1
  end

  def example_passed(notification)
    write(notification.example, "pass")
  end

  def example_pending(notification)
    write(notification.example, "skipped", notification.example.execution_result.pending_message)
  end

  def example_failed(notification)
    error = notification.example.execution_result.exception
    said = SpulReport.one_line(error.message)
    expected = defined?(RSpec::Expectations) && error.is_a?(RSpec::Expectations::ExpectationNotMetError)
    write(notification.example, "fail", expected ? said : "#{error.class}: #{said}")
  end

  private
    def write(example, outcome, reason = nil)
      @running -= 1
      name = SpulReport.one_line(example.full_description)
      name = example.location if name.empty?
      SpulReport.write("name" => name, "outcome" => outcome, "reason" => reason)
    end
end
