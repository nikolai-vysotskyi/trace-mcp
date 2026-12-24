export const DIRECTIONS = {
  up: { x: 0, y: -1 },
  down: { x: 0, y: 1 },
  left: { x: -1, y: 0 },
  right: { x: 1, y: 0 },
};

function keyOf(point) {
  return `${point.x},${point.y}`;
}

/** Классическая Змейка на сетке cols×rows. */
export class SnakeGame {
  constructor({ cols = 20, rows = 10, onScore = () => {}, onGameOver = () => {} } = {}) {
    this.cols = cols;
    this.rows = rows;
    this.onScore = onScore;
    this.onGameOver = onGameOver;
    this.reset();
  }

  reset() {
    const cy = Math.floor(this.rows / 2);
    this.snake = [
      { x: 4, y: cy },
      { x: 3, y: cy },
      { x: 2, y: cy },
    ];
    this.direction = DIRECTIONS.right;
    this.nextDirection = DIRECTIONS.right;
    this.food = this.#randomFood();
    this.score = 0;
    this.running = false;
    this.over = false;
    this.onScore(this.score);
  }

  start() {
    if (this.over) this.reset();
    this.running = true;
  }

  pause() {
    this.running = false;
  }

  turn(directionName) {
    const next = DIRECTIONS[directionName];
    if (!next) return;
    if (next.x === -this.direction.x && next.y === -this.direction.y) return;
    this.nextDirection = next;
  }

  /** Один такт игры. Возвращает true, если змея съела еду. */
  step() {
    if (!this.running || this.over) return false;
    this.direction = this.nextDirection;
    const head = this.snake[0];
    const nextHead = { x: head.x + this.direction.x, y: head.y + this.direction.y };

    if (nextHead.x < 0 || nextHead.y < 0 || nextHead.x >= this.cols || nextHead.y >= this.rows) {
      this.#finish();
      return false;
    }
    if (this.snake.some((part) => part.x === nextHead.x && part.y === nextHead.y)) {
      this.#finish();
      return false;
    }

    this.snake.unshift(nextHead);
    if (nextHead.x === this.food.x && nextHead.y === this.food.y) {
      this.score += 10;
      this.onScore(this.score);
      this.food = this.#randomFood();
      return true;
    }
    this.snake.pop();
    return false;
  }

  #randomFood() {
    for (let attempt = 0; attempt < 200; attempt += 1) {
      const point = {
        x: Math.floor(Math.random() * this.cols),
        y: Math.floor(Math.random() * this.rows),
      };
      if (!this.snake.some((part) => part.x === point.x && part.y === point.y)) return point;
    }
    return { x: 0, y: 0 };
  }

  #finish() {
    this.running = false;
    this.over = true;
    this.onGameOver(this.score);
  }
}
