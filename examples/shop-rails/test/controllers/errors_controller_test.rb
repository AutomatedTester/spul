require "test_helper"

class ErrorsControllerTest < ActionDispatch::IntegrationTest
  test "an address that is not one" do
    with_exceptions_shown { get "/no-such-page" }

    assert_response :not_found
    assert_select "h1", "Page not found"
    assert_select "nav[aria-label=Shop]"
  end

  test "something that went wrong" do
    # As when a migration was forgotten; the test's transaction puts it back.
    Product.connection.rename_table :products, :wares
    with_exceptions_shown { get root_url }

    assert_response :internal_server_error
    assert_select "[role=alert]", "Something went wrong. Try again in a moment."
    assert_select "button", "Try again"
  end

  test "a request that makes no sense" do
    with_exceptions_shown { get "/?q=%ff" }

    assert_response :bad_request
    assert_select "strong", /cannot process the request/
  end
end
