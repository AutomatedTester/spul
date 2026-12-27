class Baskets::ItemsController < ApplicationController
  def create
    keep_basket
    @product = Product.find(item_params[:product_id])
    @item = current_basket.add(@product, item_params[:quantity])

    if @item.errors.none?
      redirect_to product_path(@product), notice: "Added #{item_params[:quantity].to_i} × #{@product.name} to your basket."
    else
      render "products/show", status: :unprocessable_entity
    end
  end

  # A quantity of none takes the line away, as "One fewer" than one does.
  def update
    item = current_basket.items.find(params[:id])
    item_params[:quantity] == "0" ? item.destroy : item.update(quantity: item_params[:quantity])

    redirect_to basket_path
  end

  # It may be gone already, in another tab.
  def destroy
    current_basket.items.find_by(id: params[:id])&.destroy
    redirect_to basket_path
  end

  private
    def item_params = params.expect(basket_item: %i[product_id quantity])
end
