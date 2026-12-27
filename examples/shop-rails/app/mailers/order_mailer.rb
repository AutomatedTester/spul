class OrderMailer < ApplicationMailer
  def receipt(order)
    @order = order
    mail to: order.customer.email, subject: "Your receipt for order #{order.number}"
  end
end
