require "test_helper"

class ReceiptJobTest < ActiveJob::TestCase
  include ActionMailer::TestHelper

  # A mail provider that fails in each of these ways before it works.
  class FlakyDelivery
    cattr_accessor :failures, default: []
    def initialize(settings) = nil

    def deliver!(mail)
      failure = failures.shift
      raise failure if failure

      ActionMailer::Base.deliveries << mail
    end
  end

  setup do
    travel_to Time.utc(2026, 1, 1, 9)
    @order = checkout_for(baskets(:sams)).place
    clear_enqueued_jobs
  end

  test "sends the receipt once" do
    assert_emails 1 do
      2.times { ReceiptJob.perform_now(@order) }
    end
    assert_equal Time.current, @order.reload.receipt_sent_at
  end

  test "tries again ten minutes later when the mail provider fails" do
    with_deliveries_failing(Net::ReadTimeout, Postmark::InternalServerError, OpenSSL::SSL::SSLError) do
      3.times do
        assert_enqueued_with(job: ReceiptJob, args: [ @order ], at: 10.minutes.from_now) do
          enqueued_jobs.any? ? perform_enqueued_jobs : ReceiptJob.perform_now(@order)
        end
        assert_not_predicate @order.reload, :receipt_sent?
        travel 10.minutes
      end

      assert_emails(1) { perform_enqueued_jobs }
      assert_equal Time.current, @order.reload.receipt_sent_at
    end
  end

  test "overdue receipts are sent after all" do
    travel 4.hours

    assert_enqueued_with(job: ReceiptJob, args: [ @order ]) { OverdueReceiptsJob.perform_now }
  end

  private
    def with_deliveries_failing(*failures)
      FlakyDelivery.failures = failures
      ActionMailer::Base.add_delivery_method :flaky, FlakyDelivery
      OrderMailer.delivery_method = :flaky
      yield
    ensure
      OrderMailer.delivery_method = :test
    end
end
