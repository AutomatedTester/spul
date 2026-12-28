require "test_helper"

class CheckoutTest < ActiveSupport::TestCase
  setup { travel_to Time.utc(2026, 1, 1, 9) }

  test "says everything that is missing, once each" do
    checkout = checkout_for(baskets(:sams), card: nil, name: " ", address: "", town: "", postcode: "")

    assert_nil checkout.place
    assert_equal [
      "Enter your full name.", "Enter your address.", "Enter your town or city.", "Enter your postcode.", "Choose a card."
    ], checkout.errors.map(&:message)
  end

  test "wants a full postcode" do
    [ "EH1", "EH1 1Y", "12345", "EH1 1YZ 2" ].each do |postcode|
      checkout = checkout_for(baskets(:sams), postcode:)

      assert_not checkout.valid?, postcode
      assert_equal [ "Enter a full UK postcode, such as EH1 1YZ." ], checkout.errors[:postcode]
    end
  end

  test "writes a postcode the usual way, however it was typed" do
    { "eh11yz" => "EH1 1YZ", " sw1a  1aa " => "SW1A 1AA", "M1 1AE" => "M1 1AE" }.each do |typed, postcode|
      checkout = checkout_for(baskets(:sams), postcode: typed)

      assert_predicate checkout, :valid?
      assert_equal postcode, checkout.postcode
    end
  end

  test "declines an expired card" do
    checkout = checkout_for(baskets(:sams), card: cards(:expired))

    assert_no_difference("Order.count") { assert_nil checkout.place }
    assert_equal [ "Your Visa ending 0005 expired in 11/2025. Choose another card." ], checkout.errors[:base]
  end

  test "charges no other total than the one that was agreed to" do
    checkout = checkout_for(baskets(:sams))
    Basket.find(baskets(:sams).id).add(products(:grinder), 1)

    assert_no_difference("Order.count") { assert_nil checkout.place }
    assert_equal [ "Your basket has changed. Check the new total before you pay." ], checkout.errors[:base]
  end

  test "does not take someone else's card" do
    card = Customer.create!(name: "Alex Reid", email: "alex@example.com").cards
      .create!(brand: "Visa", last4: "1111", expiry_month: 1, expiry_year: 2030)

    assert_equal [ "Choose a card." ], checkout_for(baskets(:sams), card:).tap(&:valid?).errors[:card]
  end
end
