class ProductsController < ApplicationController
  def index
    @query = params[:q].to_s.strip
    @products = Product.matching(@query).in_catalogue_order
  end

  def show
    @product = Product.find_by!(slug: params[:slug])
    @item = BasketItem.new(product: @product, quantity: 1)
  end
end
