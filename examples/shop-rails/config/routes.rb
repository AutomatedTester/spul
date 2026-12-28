Rails.application.routes.draw do
  root "products#index"

  resources :products, only: :show, param: :slug

  resource :basket, only: :show do
    scope module: :baskets do
      resources :items, only: %i[create update destroy]
      resource :discount, only: %i[create destroy]
    end
  end

  resource :checkout, only: %i[show create]
  resources :orders, only: %i[index show], param: :number, constraints: { number: /\d+/ }

  # Reveal health status on /up that returns 200 if the app boots with no exceptions, otherwise 500.
  # Can be used by load balancers and uptime monitors to verify that the app is live.
  get "up" => "rails/health#show", as: :rails_health_check

  # What people see when a page is not there (config.exceptions_app).
  match "404", to: "errors#not_found", via: :all
end
