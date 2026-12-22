package models

import scala.collection.mutable.Map
import java.util.{List, ArrayList}

sealed abstract class User(val name: String) extends Base with Trait

object App {
  def main(args: Array[String]): Unit = {}

  val MaxRetries = 3
  var counter = 0
}

trait Service {
  def start(): Unit
}

case class Config(name: String, port: Int)

enum Color {
  case Red, Green
}

given intOrd: Ord[Int] = ???

val TopLevel: Int = 1

type Alias = String

def topLevel(x: Int): Int = x * 2

object Outer {
  class Inner {
    def ping(): Unit = {}
  }
}
