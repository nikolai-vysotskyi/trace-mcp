(() => {
  const runs = JSON.parse(document.getElementById('bench-nokia-pairs').textContent);
  const select = document.getElementById('bench-nokia-model');
  const title = document.getElementById('bench-nokia-title');
  const controls = document.querySelector('.bench-efforts');
  const results = document.getElementById('nokia-model-results');
  const models = new Map(runs.map((run) => [run.model, run.label]));
  for (const [id, label] of models) {
    const selected = id === 'claude-sonnet-5-6';
    select.add(new Option(label, id, selected, selected));
  }

  function element(tag, text) {
    const node = document.createElement(tag);
    if (text != null) node.textContent = text;
    return node;
  }

  function preview(run) {
    const side = element('div');
    side.append(element('strong', run.arm === 'with' ? 'With trace-mcp' : 'Without'));
    if (run.status !== 'ok') {
      const failed = element('div', 'Failed · no demo');
      failed.className = 'bench-failed';
      side.append(failed);
      return side;
    }
    const link = element('a');
    link.href = run.demo;
    const image = element('img');
    image.alt = `Play ${run.label}, ${run.effort} effort, ${run.arm} trace-mcp`;
    image.loading = 'lazy';
    image.src = run.image;
    link.append(image);
    side.append(link);
    return side;
  }

  function format(key, value) {
    if (value == null) return 'local';
    if (key === 'cost_usd') return '$' + value.toFixed(value < 0.01 ? 4 : value < 0.1 ? 3 : 2);
    return value < 1000 ? String(value) : (value / 1000).toFixed(value < 10000 ? 1 : 0) + 'k';
  }

  function comparison(without, withTrace) {
    const table = element('table');
    table.setAttribute('aria-label', without.label + ', ' + without.effort + ' effort');
    const head = table.createTHead().insertRow();
    for (const label of ['Metric', 'Without', 'With', 'Change']) {
      head.append(element('th', label));
    }
    const body = table.createTBody();
    for (const [label, key] of [
      ['Generation', 'output_tokens'],
      ['Prefill', 'prefill_tokens'],
      ['Cost', 'cost_usd'],
    ]) {
      const row = body.insertRow();
      row.append(element('th', label));
      for (const run of [without, withTrace]) {
        const cell = row.insertCell();
        cell.textContent = format(key, run[key]);
        if (run[key] != null) cell.title = String(run[key]);
      }
      const change = row.insertCell();
      if (
        without.status !== 'ok' ||
        withTrace.status !== 'ok' ||
        !without[key] ||
        withTrace[key] == null
      )
        continue;
      const delta = (withTrace[key] / without[key] - 1) * 100;
      const magnitude = Math.abs(delta);
      const percent = magnitude.toFixed(magnitude > 99 || magnitude < 1 ? 1 : 0);
      const badge = element('span', (delta < 0 ? '−' : delta > 0 ? '+' : '') + percent + '%');
      if (delta) badge.className = delta < 0 ? 'bench-down' : 'bench-up';
      change.append(badge);
    }
    return table;
  }

  function showEffort(effort) {
    for (const button of controls.children) {
      button.setAttribute('aria-pressed', String(button.value === effort));
    }
    for (const pair of results.children) {
      pair.classList.toggle('active', pair.dataset.effort === effort);
    }
  }

  function render() {
    const rows = runs.filter((run) => run.model === select.value);
    const efforts = [...new Set(rows.map((run) => run.effort))];
    const previous = controls.querySelector('[aria-pressed="true"]')?.value;
    title.textContent = models.get(select.value) + ' · by reasoning effort';
    controls.replaceChildren();
    results.replaceChildren();
    for (const effort of efforts) {
      const button = element('button', effort);
      button.type = 'button';
      button.value = effort;
      button.addEventListener('click', () => showEffort(effort));
      controls.append(button);
      const pair = element('article');
      pair.className = 'bench-pair';
      pair.dataset.effort = effort;
      const shots = element('div');
      shots.className = 'bench-shots';
      const [without, withTrace] = ['without', 'with'].map((arm) =>
        rows.find((run) => run.effort === effort && run.arm === arm),
      );
      shots.append(preview(without), preview(withTrace));
      pair.append(element('h4', 'Effort: ' + effort), shots, comparison(without, withTrace));
      results.append(pair);
    }
    showEffort(efforts.includes(previous) ? previous : efforts[1]);
  }

  select.addEventListener('change', render);
  render();
  select.hidden = false;
})();
