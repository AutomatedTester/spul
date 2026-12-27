require "test_helper"

class OrderTest < ActiveSupport::TestCase
  include ActiveJob::TestHelper

  setup do
    travel_to Time.utc(2026, 1, 1, 9)
    @basket = baskets(:sams)
  end

  test "keeps what was bought, and what it cost, as it was" do
    @basket.update!(discount_code: "WELCOME10")
    order = checkout_for(@basket).place
    products(:mug).update!(name: "Tin mug", price_cents: 1)

    assert_equal [ [ "Enamel mug", 12_00, 2 ], [ "House blend beans, 250 g", 8_50, 1 ] ],
      order.reload.items.pluck(:name, :price_cents, :quantity)
    assert_equal [ 32_50, "WELCOME10", 10, 3_25, 5_85, 35_10 ],
      order.values_at(:subtotal_cents, :discount_code, :discount_percent, :discount_cents, :vat_cents, :total_cents)
    assert_equal Time.current, order.placed_at
    assert_equal "Visa ending 4242", "#{order.card_brand} ending #{order.card_last4}"
  end

  test "numbers orders from 1001" do
    assert_equal 1001, checkout_for(@basket).place.number

    baskets(:empty).add(products(:mug), 1)
    assert_equal 1002, checkout_for(baskets(:empty)).place.number
  end

  test "a receipt is overdue once its job should have sent it" do
    order = checkout_for(@basket).place
    travel 2.hours
    assert_empty Order.receipt_overdue

    travel 2.hours
    assert_equal [ order ], Order.receipt_overdue

    order.update!(receipt_sent_at: Time.current)
    assert_empty Order.receipt_overdue
  end

  test "places one order for a basket that is paid for twice" do
    first = second = nil

    assert_enqueued_jobs 1, only: ReceiptJob do
      first = checkout_for(@basket).place
      second = checkout_for(Basket.find(@basket.id)).place
    end
    assert_equal first, second
  end
end
