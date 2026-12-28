require "test_helper"

class ProductTest < ActiveSupport::TestCase
  test "matches when every word is in the name or the description" do
    assert_equal [ products(:mug) ], Product.matching("campfire MUG")
    assert_empty Product.matching("campfire grinder")
  end

  test "matches everything when nothing was typed" do
    assert_equal products(:beans, :mug, :grinder), Product.matching(" ").in_catalogue_order
  end

  test "takes wildcards for what they are" do
    assert_empty Product.matching("%")
    assert_empty Product.matching("_")
  end
end
