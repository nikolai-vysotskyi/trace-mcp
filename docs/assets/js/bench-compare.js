(() => {
  const select = document.getElementById('bench-nokia-model');
  const pairs = JSON.parse(document.getElementById('bench-nokia-pairs').textContent);
  const modelDetail = select.parentElement.querySelector('.bench-model-id');
  const status = select.parentElement.querySelector('.bench-model-status');
  const defaultDetail = modelDetail.textContent;
  let duel = document.getElementById('bench-nokia');
  const defaultDuel = duel.cloneNode(true);

  function updateCard(card, model, arm) {
    const demo = model.arms[arm];
    card.setAttribute('href', demo.href);
    const img = card.querySelector('img');
    img.alt = `Nokia 3310 built by ${model.name} ${arm} trace-mcp. ${demo.observation}`;
    img.src = demo.image;
    card.querySelector('.bench-side-play').firstChild.textContent = 'Play the demo ';

    const stats = card.querySelectorAll('.bench-stat');
    const measurements = [
      [demo.tokens, 'total tokens'],
      [demo.time, 'wall time'],
      [demo.cost, model.apiPricePerMillion ? 'estimated API cost' : 'reported cost'],
    ];
    measurements.forEach(([value, label], index) => {
      const stat = stats[index];
      if (value === null) {
        stat.remove();
        return;
      }
      stat.querySelector('strong').textContent = value;
      stat.querySelector('small').textContent = label;
    });
  }

  function updateComparison() {
    const model = pairs[select.value];
    const next = defaultDuel.cloneNode(true);
    modelDetail.textContent = model ? model.effort : defaultDetail;

    if (model) {
      next.querySelector('.bench-duel-title').textContent = 'One prompt, both arms';
      next.querySelector('.bench-save strong').textContent = model.saving;
      next.querySelector('.bench-duel-task').textContent =
        `Both demos loaded in headless Chrome without JavaScript errors. ` +
        `WITHOUT: ${model.arms.without.observation} WITH: ${model.arms.with.observation}`;
      updateCard(next.querySelector('.bench-side-against'), model, 'without');
      updateCard(next.querySelector('.bench-side-with'), model, 'with');

      const foot = next.querySelector('.bench-duel-foot');
      const link = foot.querySelector('a');
      link.href = '#nokia-model-results';
      link.textContent = 'Published results and caveats →';
      foot.replaceChildren(
        `n=${model.runs} per arm. Total tokens include cache reads. The WITH demo was also played through; its known defects are listed with the results. `,
        link,
      );
    }

    duel.replaceWith(next);
    duel = next;
    const [without, withTrace] = [...duel.querySelectorAll('.bench-stat-primary')].map((stat) =>
      [...stat.children].map((part) => part.textContent).join(' '),
    );
    status.textContent = `Comparison updated. Without trace-mcp: ${without}. With trace-mcp: ${withTrace}.`;
  }

  select.addEventListener('change', updateComparison);
  if (select.value !== 'deepseek') updateComparison();
  select.parentElement.querySelector('[data-model-fallback]').hidden = true;
  select.hidden = false;
})();
