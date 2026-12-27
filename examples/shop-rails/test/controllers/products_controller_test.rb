require "test_helper"

class ProductsControllerTest < ActionDispatch::IntegrationTest
  test "lists the catalogue" do
    get root_url

    assert_response :success
    assert_select "h1", "Catalogue"
    assert_select "ul[aria-label=Products] li", 3
    assert_select "li", /Enamel mug\s+£12\.00/
  end

  test "searches, and keeps what was typed" do
    get root_url(q: "mug")

    assert_select "ul[aria-label=Products] a", text: "Enamel mug", count: 1
    assert_select "input[type=search][value=mug]"
  end

  test "says that nothing was found, without trusting what was typed" do
    get root_url(q: "<b>teapot")

    assert_select "p", "No products match “<b>teapot”."
    assert_select "ul[aria-label=Products]", false
  end

  test "shows a product" do
    get product_url(products(:mug))

    assert_select "h1", "Enamel mug"
    assert_select "input[type=number][min='1'][max='99'][value='1']"
  end

  test "answers with a page of its own when a product is not there" do
    with_exceptions_shown { get product_url("teapot") }

    assert_response :not_found
    assert_select "h1", "Page not found"
    assert_select "a[href='/']", "Go to the catalogue"
  end
end
