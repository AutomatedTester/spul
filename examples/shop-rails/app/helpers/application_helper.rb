module ApplicationHelper
  # Pence as a person reads them: £1,234.50.
  def pounds(cents) = Pounds.format(cents)
end
