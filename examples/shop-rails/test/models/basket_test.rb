require "test_helper"

class BasketTest < ActiveSupport::TestCase
  setup { @basket = baskets(:sams) }

  test "adds to the line of a product that is there already" do
    assert_no_difference -> { @basket.items.count } do
      @basket.add(products(:mug), 3)
    end
    assert_equal 5, basket_items(:two_mugs).reload.quantity
  end

  test "keeps lines in the order they were first added in" do
    @basket.add(products(:grinder), 1)
    @basket.add(products(:mug), 1)

    basket_items(:two_mugs).touch

    assert_equal products(:mug, :beans, :grinder), @basket.items.reload.map(&:product)
  end

  test "holds at most 99 of a product" do
    assert @basket.add(products(:mug), 97).errors.none?

    item = @basket.add(products(:mug), 1)
    assert_equal [ "Choose a quantity from 1 to 99." ], item.errors[:quantity]
    assert_equal 99, basket_items(:two_mugs).reload.quantity
  end

  test "adds only whole numbers from 1 to 99" do
    [ 0, -1, 100, "", "abc", "2.7", nil ].each do |quantity|
      item = @basket.add(products(:mug), quantity)

      assert_equal [ "Choose a quantity from 1 to 99." ], item.errors[:quantity], quantity.inspect
      assert_equal 2, basket_items(:two_mugs).reload.quantity
    end
  end

  test "takes a code without regard to case" do
    assert @basket.update(discount_code: " welcome10 ")
    assert_equal discounts(:welcome), @basket.discount
  end

  test "refuses a code that does not exist" do
    assert_not @basket.update(discount_code: "nope")
    assert_equal [ "NOPE is not a discount code." ], @basket.errors[:discount_code]
  end

  test "refuses a code whose subtotal is not reached" do
    assert_not @basket.update(discount_code: "BULK")
    assert_equal [ "BULK needs a subtotal of £50.00 or more." ], @basket.errors[:discount_code]
  end

  test "keeps the code it has when another is refused" do
    @basket.update!(discount_code: "WELCOME10")

    assert_not @basket.update(discount_code: "nope")
    assert_equal discounts(:welcome), @basket.discount
  end

  test "gives the best tier of a code that the subtotal reaches" do
    @basket.add(products(:grinder), 1) # £72.45
    @basket.update!(discount_code: "BULK")
    assert_equal 5, @basket.discount.percent

    @basket.add(products(:grinder), 1) # £112.40
    assert_equal 10, @basket.discount.percent
  end

  test "keeps a code that is no longer reached, and takes nothing off for it" do
    @basket.add(products(:grinder), 1)
    @basket.update!(discount_code: "BULK")
    @basket.items.find_by!(product: products(:grinder)).destroy

    assert_nil @basket.discount
    assert_equal 0, @basket.quote.discount_cents
  end
end
