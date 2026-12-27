class ApplicationMailer < ActionMailer::Base
  default from: "The coffee shop <orders@shop.example>"
  layout "mailer"
  helper :application
end
