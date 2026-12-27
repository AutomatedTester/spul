class ReceiptJob < ApplicationJob
  # The mail provider's bad days, and the network's.
  retry_on Postmark::Error, IOError, OpenSSL::SSL::SSLError, SocketError, SystemCallError, Timeout::Error,
    wait: 10.minutes, jitter: 0, attempts: 12

  def perform(order)
    return if order.receipt_sent?

    OrderMailer.receipt(order).deliver_now
    order.update!(receipt_sent_at: Time.current)
  end
end
