class CheckoutsController < ApplicationController
  before_action :show_order_if_paid
  before_action :require_something_to_pay_for

  def show
    @checkout = Checkout.new(basket: current_basket, customer: Current.customer)
  end

  def create
    @checkout = Checkout.new(basket: current_basket, customer: Current.customer, **checkout_params)

    if order = @checkout.place
      confirm order
    else
      render :show, status: :unprocessable_entity
    end
  end

  private
    # The basket was paid for, and the browser does not know: it was in another
    # tab, or the answer never arrived.
    def show_order_if_paid
      order = Current.customer.orders.find_by(basket_id: cookies.signed[:basket_id]) if cookies.signed[:basket_id]
      confirm order if order
    end

    def require_something_to_pay_for
      redirect_to basket_path if current_basket.items.none?
    end

    def confirm(order)
      forget_basket
      redirect_to order_path(order), notice: "Thank you. Your order is confirmed."
    end

    def checkout_params = params.expect(checkout: %i[name address town postcode card_id agreed_total_cents])
end
