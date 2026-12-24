export const LCD_WIDTH = 84;
export const LCD_HEIGHT = 48;
export const LCD_BG = '#9bbc0f';
export const LCD_INK = '#0f380f';

/** Рисует пиксели на LCD-экране 84×48 через Canvas 2D. */
export class Lcd {
  constructor(canvas) {
    this.canvas = canvas;
    this.ctx = canvas.getContext('2d');
    this.ctx.imageSmoothingEnabled = false;
    this.clear();
  }

  clear() {
    this.ctx.fillStyle = LCD_BG;
    this.ctx.fillRect(0, 0, LCD_WIDTH, LCD_HEIGHT);
  }

  text(value, x = 2, y = 8, color = LCD_INK) {
    this.ctx.fillStyle = color;
    this.ctx.font = '7px monospace';
    this.ctx.textBaseline = 'top';
    this.ctx.fillText(String(value), x, y);
  }

  rect(x, y, width, height, color = LCD_INK) {
    this.ctx.fillStyle = color;
    this.ctx.fillRect(Math.round(x), Math.round(y), Math.round(width), Math.round(height));
  }

  line(x0, y0, x1, y1, color = LCD_INK) {
    this.ctx.strokeStyle = color;
    this.ctx.lineWidth = 1;
    this.ctx.beginPath();
    this.ctx.moveTo(x0 + 0.5, y0 + 0.5);
    this.ctx.lineTo(x1 + 0.5, y1 + 0.5);
    this.ctx.stroke();
  }

  /** Рамка в 1 пиксель. */
  border(x = 0, y = 0, width = LCD_WIDTH, height = LCD_HEIGHT, color = LCD_INK) {
    this.ctx.strokeStyle = color;
    this.ctx.lineWidth = 1;
    this.ctx.strokeRect(x + 0.5, y + 0.5, width - 1, height - 1);
  }
}
