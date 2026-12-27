require "test_helper"

class QuoteTest < ActiveSupport::TestCase
  test "adds VAT to the subtotal" do
    quote = Quote.new(subtotal_cents: 32_50)

    assert_equal [ 0, 6_50, 39_00 ], [ quote.discount_cents, quote.vat_cents, quote.total_cents ]
  end

  test "takes the discount off before VAT" do
    quote = Quote.new(subtotal_cents: 32_50, discount: discounts(:welcome))

    assert_equal [ 3_25, 5_85, 35_10 ], [ quote.discount_cents, quote.vat_cents, quote.total_cents ]
  end

  test "rounds half a penny up" do
    quote = Quote.new(subtotal_cents: 25, discount: discounts(:welcome))

    assert_equal 3, quote.discount_cents # 2.5
    assert_equal 4, quote.vat_cents      # 4.4
  end
end
