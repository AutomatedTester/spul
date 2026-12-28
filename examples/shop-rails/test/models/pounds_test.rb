require "test_helper"

class PoundsTest < ActiveSupport::TestCase
  test "formats pence as pounds" do
    assert_equal "£0.05", Pounds.format(5)
    assert_equal "£1,234.50", Pounds.format(1_234_50)
  end
end
