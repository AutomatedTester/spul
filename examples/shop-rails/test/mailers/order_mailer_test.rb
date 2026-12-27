require "test_helper"

class OrderMailerTest < ActionMailer::TestCase
  setup { travel_to Time.utc(2026, 1, 1, 9) }

  test "receipt" do
    baskets(:sams).update!(discount_code: "WELCOME10")
    mail = OrderMailer.receipt(checkout_for(baskets(:sams)).place)

    assert_equal [ "sam@example.com" ], mail.to
    assert_equal "Your receipt for order 1001", mail.subject

    [ mail.text_part, mail.html_part ].each do |part|
      body = part.decoded.force_encoding("UTF-8")
      [ "1 January 2026", "2 × Enamel mug: £24.00", "−£3.25", "£35.10", "Visa ending 4242", "EH1 2QE" ].each do |text|
        assert_includes body, text
      end
    end
  end
end
