Rails.application.routes.draw do
  root to: 'home#index'
  namespace :api do
    resources :posts
  end
  scope '/v1' do
    get '/about', to: 'pages#about'
  end
  resources :users
  resource :profile
  get '/legacy', to: 'legacy#show'
end
