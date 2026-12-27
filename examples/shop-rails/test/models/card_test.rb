require "test_helper"

class CardTest < ActiveSupport::TestCase
  test "works until the end of its month" do
    travel_to Time.utc(2025, 11, 30, 23, 59, 59)
    assert_not cards(:expired).expired?

    travel_to Time.utc(2025, 12, 1)
    assert_predicate cards(:expired), :expired?
  end

  test "is known by its brand and last four digits" do
    assert_equal "Visa ending 0005", cards(:expired).name
    assert_equal "11/2025", cards(:expired).expiry
  end
end
