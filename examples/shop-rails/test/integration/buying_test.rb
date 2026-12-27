require "test_helper"

class BuyingTest < ActionDispatch::IntegrationTest
  include ActiveJob::TestHelper

  setup do
    travel_to Time.utc(2026, 1, 1, 9)
    post basket_items_url, params: { basket_item: { product_id: products(:beans).id, quantity: 1 } }
  end

  test "paying for a basket" do
    get checkout_url
    assert_select "button", "Pay £10.20"
    assert_select "label", "Visa ending 4242, expires 12/2030"
    assert_select "label", "Visa ending 0005, expired 11/2025"
    assert_select "input[required]", false

    pay
    assert_redirected_to order_url("1001")
    follow_redirect!
    assert_select "[role=status]", "Thank you. Your order is confirmed."
    assert_select "p", "Placed on 1 January 2026."
    assert_select "p", "Paid £10.20 with Visa ending 4242."
    assert_select "p", "A receipt is on its way to sam@example.com."

    perform_enqueued_jobs
    get order_url("1001")
    assert_select "[role=status]", false
    assert_select "p", "A receipt was sent to sam@example.com."

    get basket_url
    assert_select "p", "Your basket is empty."
    get orders_url
    assert_select "li", /Order 1001\s+1 January 2026\s+£10\.20/
  end

  test "a form that is refused keeps what was typed" do
    pay name: "", town: "Leith", postcode: "EH1"

    assert_response :unprocessable_entity
    assert_select "input[aria-invalid=true][aria-describedby=checkout_name_error]"
    assert_select "#checkout_name_error", "Enter your full name."
    assert_select "#checkout_postcode_error", "Enter a full UK postcode, such as EH1 1YZ."
    assert_select "input[value=Leith]"
    assert_select "input[type=radio][checked]", 1
  end

  test "an expired card is declined" do
    pay card_id: cards(:expired).id

    assert_response :unprocessable_entity
    assert_select "[role=alert]", "Your Visa ending 0005 expired in 11/2025. Choose another card."
    assert_equal 0, Order.count
  end

  test "a basket that changed in another tab is not paid for unseen" do
    get checkout_url
    post basket_items_url, params: { basket_item: { product_id: products(:mug).id, quantity: 1 } }
    pay

    assert_select "[role=alert]", "Your basket has changed. Check the new total before you pay."
    assert_select "input[type=hidden][name='checkout[agreed_total_cents]'][value='2460']"
    assert_select "button", "Pay £24.60"
  end

  test "paying again from another tab shows the order there is" do
    paid = cookies.to_hash
    pay
    paid.each { |name, value| cookies[name] = value }

    get basket_url
    assert_select "p", "Your basket is empty."

    assert_no_difference("Order.count") { pay }
    assert_redirected_to order_url("1001")
    follow_redirect!
    assert_select "[role=status]", "Thank you. Your order is confirmed."
    assert_predicate cookies[:basket_id], :blank?
  end

  test "what is added after paying goes in a new basket" do
    paid = cookies.to_hash
    pay
    paid.each { |name, value| cookies[name] = value }
    post basket_items_url, params: { basket_item: { product_id: products(:mug).id, quantity: 1 } }

    assert_equal [ products(:beans) ], Order.last.basket.items.map(&:product)
    get basket_url
    assert_select "[role=group]", 1
  end

  test "orders are listed newest first" do
    get orders_url
    assert_select "p", "You have not ordered anything yet."

    pay
    post basket_items_url, params: { basket_item: { product_id: products(:beans).id, quantity: 1 } }
    pay
    get orders_url
    assert_equal [ "Order 1002", "Order 1001" ], css_select(".orders a").map(&:text)
  end

  test "there is nothing to check out in an empty basket" do
    delete basket_item_url(BasketItem.last)
    get checkout_url

    assert_redirected_to basket_url
  end

  test "someone else's order is not there" do
    pay
    Order.last.update!(customer: Customer.create!(name: "Alex Reid", email: "alex@example.com"))

    get order_url("1001")
    assert_response :not_found
  end

  test "an order's address is its number and nothing else" do
    pay

    with_exceptions_shown { get "/orders/1001abc" }
    assert_response :not_found
  end

  private
    def pay(**fields)
      post checkout_url, params: { checkout: { **CheckoutTestHelper::DELIVERY, card_id: cards(:visa).id, agreed_total_cents: 10_20, **fields } }
    end
end
