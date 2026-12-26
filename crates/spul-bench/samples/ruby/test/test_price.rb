# frozen_string_literal: true

require "minitest/autorun"
require "sample/price"

class TestPrice < Minitest::Test
  def test_a_few_cost_their_full_price
    assert_equal 2880, Sample::Price.for(2, 1440)
  end

  def test_ten_or_more_are_a_tenth_off
    assert_equal 12_960, Sample::Price.for(10, 1440)
  end
end
