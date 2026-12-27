class OrdersController < ApplicationController
  def index
    @orders = Current.customer.orders.newest_first
  end

  def show
    @order = Current.customer.orders.find_by!(number: params[:number])
  end
end
