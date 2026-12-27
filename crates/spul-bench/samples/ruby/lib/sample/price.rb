# frozen_string_literal: true

module Sample
  module Price
    EDITION = 0

    # The price in cents of +quantity+ at +cents+ each, a tenth off from ten.
    def self.for(quantity, cents)
      full = quantity * cents
      quantity >= 10 ? full - (full / 10.0).round : full
    end
  end
end
