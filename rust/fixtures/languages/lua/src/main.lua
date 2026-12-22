local M = {}

function greet(name)
  print(name)
end

local function helper(x)
  return x * 2
end

function M.new()
  return {}
end

function M:process(data)
  return data
end

M.run = function(x)
  return x
end

local json = require("dkjson")
local util = require 'module.util'
local ok, optional = pcall(require, "optional_mod")
local long = require [[module.long]]

-- local ignored = require("ignored.one")
--[[
local ignored2 = require "ignored.two"
]]

local marker = "--not a comment"; local real = require("real.mod")
local text = [[
require("phantom.mod")
]]

return M
