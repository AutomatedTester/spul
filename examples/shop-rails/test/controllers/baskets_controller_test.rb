require "test_helper"

class BasketsControllerTest < ActionDispatch::IntegrationTest
  test "starts empty" do
    get basket_url

    assert_select "p", "Your basket is empty."
    assert_no_difference("Basket.count") { get root_url }
  end

  test "adds a product, and says so" do
    add products(:mug), 2
    assert_redirected_to product_url(products(:mug))
    follow_redirect!

    assert_select "[role=status]", "Added 2 × Enamel mug to your basket."
    assert_select "nav a[href='/basket'] [aria-hidden=true]", "2"
  end

  test "refuses a quantity that is out of range, and keeps what was typed" do
    add products(:mug), 100

    assert_response :unprocessable_entity
    assert_select "#quantity_error", "Choose a quantity from 1 to 99."
    assert_select "input[type=number][value='100']"
  end

  test "refuses a quantity that is not a number, also of what is in it" do
    add products(:mug)

    [ "0", "", "-1", "2.5", "many" ].each do |quantity|
      add products(:mug), quantity
      assert_select "#quantity_error", "Choose a quantity from 1 to 99."
    end
    assert_equal 1, BasketItem.last.quantity
  end

  test "lets the shop say what is wrong, and not the browser" do
    get product_url(products(:mug))

    assert_select "form.add-to-basket[novalidate]"
  end

  test "is still there when the browser is opened again" do
    add products(:mug)
    assert_match(/basket_id=[^;]+;.*expires=/i, Array(response.headers["Set-Cookie"]).join("\n"))

    get basket_url
    assert_select "[role=group]", 1
  end

  test "is somebody else's in another browser" do
    add products(:mug)

    open_session do |other|
      other.get basket_url
      other.assert_select "p", "Your basket is empty."
    end
  end

  test "changes quantities, and takes a line away after its last" do
    add products(:mug)
    get basket_url
    press "One more"
    assert_select ".basket-item__price", "2 × £12.00"
    assert_select "table[aria-label='Order summary'] tr", /Total\s*£28\.80/

    press "One fewer"
    press "One fewer"
    assert_select "p", "Your basket is empty."
  end

  test "cannot go past 99" do
    add products(:mug), 99
    get basket_url

    assert_select "button[disabled]", "One more"
  end

  test "removes a line" do
    add products(:mug)
    get basket_url
    press "Remove"

    assert_select "p", "Your basket is empty."
  end

  test "removes a line, also when it is gone already" do
    add products(:mug)
    item = BasketItem.last

    2.times do
      delete basket_item_url(item)
      assert_redirected_to basket_url
    end
    assert_not BasketItem.exists?(item.id)
  end

  test "leaves the lines of other baskets alone" do
    add products(:grinder)
    delete basket_item_url(basket_items(:two_mugs))

    assert BasketItem.exists?(basket_items(:two_mugs).id)
  end

  test "applies a code, and removes it" do
    add products(:mug), 2
    post basket_discount_url, params: { basket: { discount_code: "welcome10" } }
    follow_redirect!

    assert_select "p", "WELCOME10 applied."
    assert_select "tr", /VAT\s*£4\.32/
    assert_select "tr", /Discount WELCOME10 \(10%\)\s*−£2\.40/

    press "Remove WELCOME10"
    assert_select "input[name='basket[discount_code]']"
    assert_select "tr", /Total\s*£28\.80/
  end

  test "says why a code does not apply, once, beside its field" do
    add products(:mug)
    post basket_discount_url, params: { basket: { discount_code: "nope" } }

    assert_response :unprocessable_entity
    assert_select "input[aria-invalid=true][aria-describedby=basket_discount_code_error][value=nope]"
    assert_select "p", text: "NOPE is not a discount code.", count: 1
  end

  test "a code that is refused leaves the one there is" do
    add products(:mug), 2
    post basket_discount_url, params: { basket: { discount_code: "WELCOME10" } }
    post basket_discount_url, params: { basket: { discount_code: "NOPE" } }

    assert_select "p", "NOPE is not a discount code."
    assert_select "tr", /Discount WELCOME10/
  end

  test "says what a code needs once it is no longer reached" do
    add products(:grinder), 2
    post basket_discount_url, params: { basket: { discount_code: "BULK" } }
    get basket_url
    press "One fewer"

    assert_select "p", "BULK needs a subtotal of £50.00 or more."
    assert_select "button", "Remove BULK"
  end

  private
    def add(product, quantity = 1)
      post basket_items_url, params: { basket_item: { product_id: product.id, quantity: } }
    end

    # Submits the form of a button on the page that was read last.
    def press(name)
      form = css_select("form.button_to").find { |form| form.text.strip == name }
      fields = form.css("input").to_h { |input| [ input["name"], input["value"] ] }
      post form["action"], params: fields
      follow_redirect!
    end
end
