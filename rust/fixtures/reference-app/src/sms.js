/** Черновик SMS с ограничением длины и условной отправкой. */
export class SmsComposer {
  constructor({ maxLength = 160 } = {}) {
    this.maxLength = maxLength;
    this.text = '';
    this.sent = [];
  }

  get count() {
    return this.text.length;
  }

  get remaining() {
    return this.maxLength - this.text.length;
  }

  append(value) {
    const chunk = String(value);
    if (!chunk) return false;
    this.text = `${this.text}${chunk}`.slice(0, this.maxLength);
    return true;
  }

  backspace() {
    this.text = this.text.slice(0, -1);
  }

  clear() {
    this.text = '';
  }

  canSend() {
    return this.text.trim().length > 2 && this.text.length <= this.maxLength;
  }

  send() {
    if (!this.canSend()) {
      return { ok: false, reason: 'Слишком короткое сообщение' };
    }
    const message = { text: this.text, at: new Date().toISOString() };
    this.sent.push(message);
    this.text = '';
    return { ok: true, message };
  }
}
