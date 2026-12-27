# Receipts whose own job never got through, or never got as far as the queue.
class OverdueReceiptsJob < ApplicationJob
  def perform
    Order.receipt_overdue.find_each { |order| ReceiptJob.perform_later(order) }
  end
end
