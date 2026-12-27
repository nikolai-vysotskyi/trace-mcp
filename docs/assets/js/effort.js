// Effort page: effort switch and enlarged pair. Without this script every pair
// is still visible and each screenshot links to its full-size image.
(() => {
  const root = document.getElementById('effort-matrix');
  if (!root) return;

  const filter = root.querySelector('.fx-filter');
  filter.hidden = false;
  filter.addEventListener('click', (event) => {
    const button = event.target.closest('button');
    if (!button) return;
    root.dataset.show = button.dataset.show;
    for (const b of filter.querySelectorAll('button')) {
      b.setAttribute('aria-pressed', String(b === button));
    }
  });

  const dialog = document.createElement('dialog');
  if (!dialog.showModal) return;
  dialog.className = 'fx-dialog';
  dialog.setAttribute('aria-labelledby', 'fx-dialog-title');
  dialog.innerHTML =
    '<div class="fx-dialog-head"><h2 id="fx-dialog-title" aria-live="polite"></h2>' +
    '<button type="button" data-step="-1">Previous</button>' +
    '<button type="button" data-step="1">Next</button>' +
    '<button type="button" data-close>Close</button></div><div class="fx-dialog-body"></div>';
  document.body.append(dialog);

  const cells = [...root.querySelectorAll('.fx-cell')].filter((c) => c.querySelector('a.fx-shot'));
  let current = 0;

  function show(index) {
    current = (index + cells.length) % cells.length;
    const cell = cells[current];
    dialog.querySelector('h2').textContent = cell.dataset.title;
    const parts = [...cell.querySelectorAll('.fx-pair, .fx-metrics')].map((n) => n.cloneNode(true));
    for (const part of parts) {
      for (const shot of part.querySelectorAll('a.fx-shot')) shot.href = shot.dataset.demo;
    }
    dialog.querySelector('.fx-dialog-body').replaceChildren(...parts);
  }

  root.addEventListener('click', (event) => {
    const shot = event.target.closest('a.fx-shot');
    if (!shot || event.metaKey || event.ctrlKey || event.shiftKey) return;
    event.preventDefault();
    show(cells.indexOf(shot.closest('.fx-cell')));
    dialog.showModal();
  });
  dialog.addEventListener('click', (event) => {
    const step = event.target.closest('[data-step]');
    if (step) show(current + Number(step.dataset.step));
    else if (event.target === dialog || event.target.closest('[data-close]')) dialog.close();
  });
  dialog.addEventListener('keydown', (event) => {
    if (event.key === 'ArrowRight') show(current + 1);
    if (event.key === 'ArrowLeft') show(current - 1);
  });
})();
