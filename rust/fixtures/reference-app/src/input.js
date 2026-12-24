/** Нормализует клавиатурные события в имена кнопок. */
export function normalizeKey(event) {
  if (event.key === ' ') return 'Space';
  if (event.key === 'Enter') return 'Enter';
  if (event.key === 'Backspace') return 'Backspace';
  if (event.key.startsWith('Arrow')) return event.key;
  if (event.key >= '1' && event.key <= '3') return event.key;
  return event.key;
}

/** Подключает физическую клавиатуру и экранные кнопки к одному обработчику. */
export function bindInput(root, onKey) {
  root.addEventListener('keydown', (event) => {
    if (event.target instanceof HTMLInputElement) return;
    onKey(normalizeKey(event), event);
  });
  root.querySelectorAll('[data-key]').forEach((button) => {
    button.addEventListener('click', () => onKey(button.dataset.key, null));
  });
}
