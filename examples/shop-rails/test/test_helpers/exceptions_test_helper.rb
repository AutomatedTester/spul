module ExceptionsTestHelper
  # Answers exceptions as production does, with a page and not a report.
  def with_exceptions_shown
    env = Rails.application.env_config
    before = env.slice("action_dispatch.show_exceptions", "action_dispatch.show_detailed_exceptions")
    env.merge!("action_dispatch.show_exceptions" => :all, "action_dispatch.show_detailed_exceptions" => false)
    yield
  ensure
    env.merge!(before)
  end
end
