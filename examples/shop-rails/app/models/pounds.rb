module Pounds
  # Pence as a person reads them: £1,234.50.
  def self.format(cents)
    ActiveSupport::NumberHelper.number_to_currency(cents.to_d / 100, unit: "£")
  end
end
