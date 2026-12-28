# Stands in for public/404.html, so that a page that is not there still looks
# like the shop.
class ErrorsController < ApplicationController
  skip_forgery_protection

  def not_found
    render status: :not_found, formats: :html
  end
end
