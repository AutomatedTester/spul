class Baskets::DiscountsController < ApplicationController
  def create
    if current_basket.update(params.expect(basket: :discount_code))
      redirect_to basket_path
    else
      render "baskets/show", status: :unprocessable_entity
    end
  end

  def destroy
    current_basket.update!(discount_code: nil)
    redirect_to basket_path
  end
end
