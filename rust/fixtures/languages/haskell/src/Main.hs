module Data.Sample where

import Data.Map
import qualified Data.Set as Set

data Maybe a = Nothing | Just a

newtype UserId = UserId Int

type Name = String

type family Elem c

class Eq a where
  (==) :: a -> a -> Bool

instance Show a => Show (Foo a)

main :: IO ()
main = putStrLn "hello"
