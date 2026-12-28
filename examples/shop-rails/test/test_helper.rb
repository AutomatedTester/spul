ENV["RAILS_ENV"] ||= "test"
require_relative "../config/environment"
require "rails/test_help"
require_relative "test_helpers/checkout_test_helper"
require_relative "test_helpers/exceptions_test_helper"

module ActiveSupport
  class TestCase
    # Run tests in parallel with specified workers. Windows cannot fork them.
    parallelize(workers: Process.respond_to?(:fork) ? :number_of_processors : 1)

    # Setup all fixtures in test/fixtures/*.yml for all tests in alphabetical order.
    fixtures :all

    include CheckoutTestHelper
    include ExceptionsTestHelper
  end
end
