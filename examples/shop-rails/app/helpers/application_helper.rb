module ApplicationHelper
  # Pence as a person reads them: £1,234.50.
  def pounds(cents) = Pounds.format(cents)

  # Sets the page's title, and gives it back for the heading.
  def title(text)
    content_for(:title, text)
    text
  end

  # Whether the page on screen is the one with this title, whatever address
  # it was drawn for: a form that is refused draws its page again.
  def on_page?(title) = content_for(:title) == title

  def navigation_link_to(name, path)
    link_to(name, path, aria: ({ current: "page" } if on_page?(name)))
  end

  def expiry_of(card)
    "#{card.expired? ? "expired" : "expires"} #{card.expiry}"
  end
end
