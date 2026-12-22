import Foundation
import UIKit

protocol Drawable {
  func draw()
  var bounds: Rect { get }
}

enum Direction {
  case north, south
  case east
}

public final class Vehicle: Base, Proto {
  private var speed: Int = 0
  static let maxSpeed = 240
  lazy var engine = Engine()

  init(speed: Int) {
    self.speed = speed
  }

  deinit {
    cleanup()
  }

  subscript(index: Int) -> Int {
    return index
  }

  static func make() -> Vehicle {
    return Vehicle(speed: 0)
  }

  override func drive() {
    accelerate()
  }
}

struct Point {
  var x: Double
  var y: Double
}

let maxRetries = 5
var currentCount = 0

typealias Completion = (Bool) -> Void

extension String {
  typealias Chars = [Character]

  func trimmed() -> String {
    return self
  }
}
