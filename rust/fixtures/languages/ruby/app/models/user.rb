require 'json'
require_relative '../services/greeter'

module Concerns
  module Searchable
    def search(query)
      query
    end
  end

  include Searchable
end

class User < ApplicationRecord
  include Comparable
  extend ClassMethods
  prepend Trackable

  attr_accessor :name, :email
  attr_reader :id

  VERSION = "1.0.0"

  def initialize(name)
    @name = name
  end

  def full_name
    "#{first_name} #{last_name}"
  end

  def self.load(id)
    require 'json'
    find(id)
  end
end

def top_fn
end

TOP_CONST = 1
