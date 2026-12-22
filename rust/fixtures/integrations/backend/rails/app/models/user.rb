class User < ApplicationRecord
  has_many :posts
  has_one :profile
  belongs_to :organization
  has_and_belongs_to_many :roles

  validates :email, presence: true, uniqueness: true
  validates :name
end
