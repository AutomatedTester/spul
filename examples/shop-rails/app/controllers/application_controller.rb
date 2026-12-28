class ApplicationController < ActionController::Base
  include CurrentBasket

  # Only allow modern browsers supporting webp images, web push, badges, import maps, CSS nesting, and CSS :has.
  allow_browser versions: :modern

  # Changes to the importmap will invalidate the etag for HTML responses
  stale_when_importmap_changes

  before_action :set_current_customer

  private
    # The shop has one customer, who is always signed in.
    def set_current_customer
      Current.customer = Customer.first!
    end
end
