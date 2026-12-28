(() => {
  const runs = JSON.parse(document.getElementById('bench-nokia-pairs').textContent);
  const select = document.getElementById('bench-nokia-model');
  const order = document.getElementById('bench-nokia-order');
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

  function preview(run, label) {
    const side = element('div');
    side.append(element('strong', label));
    if (run?.status !== 'ok') {
      const failed = element(
        'div',
        run?.status === 'failed' ? 'Failed · no demo' : 'No verified demo',
      );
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

  function comparison(label, effort, without, withTrace) {
    const table = element('table');
    table.setAttribute('aria-label', label + ', ' + effort + ' effort: token use and cost');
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
        cell.textContent = run ? format(key, run[key]) : '—';
        if (run?.[key] != null) cell.title = String(run[key]);
      }
      const change = row.insertCell();
      if (
        without?.status !== 'ok' ||
        withTrace?.status !== 'ok' ||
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

  function validation(run) {
    if (run?.status === 'ok') return 'Passed';
    if (run?.status === 'failed') return 'Failed';
    return 'Unknown';
  }

  function validationGain(without, withTrace) {
    if ([without, withTrace].some((run) => validation(run) === 'Unknown')) return null;
    return Number(withTrace.status === 'ok') - Number(without.status === 'ok');
  }

  function qualityBreakdown(without, withTrace, gain) {
    const outcome = gain === null ? 'Unknown' : gain > 0 ? 'Gain' : gain < 0 ? 'Regression' : 'Tie';
    const details = element('details');
    details.className = 'bench-quality';
    const steps = element('ol');
    steps.append(
      element('li', 'Stock agent output: ' + validation(without)),
      element('li', 'trace-mcp oneshot output: ' + validation(withTrace)),
      element('li', 'Paired result: ' + outcome),
    );
    details.append(
      element(
        'summary',
        `Validation: ${outcome} (${validation(without)} → ${validation(withTrace)})`,
      ),
      steps,
    );
    return details;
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
    const levels = ['minimal', 'low', 'medium', 'high', 'xhigh', 'max'];
    const effortRank = (effort) =>
      levels.includes(effort) ? levels.indexOf(effort) : levels.length;
    const pairs = [...new Set(rows.map((run) => run.effort))]
      .map((effort) => {
        const [without, withTrace] = ['without', 'with'].map((arm) =>
          rows.find((run) => run.effort === effort && run.arm === arm),
        );
        return { effort, without, withTrace, gain: validationGain(without, withTrace) };
      })
      .sort((a, b) => effortRank(a.effort) - effortRank(b.effort));
    const ordered = [...pairs].sort((a, b) => {
      const gainOrder = order.value === 'quality' ? (b.gain ?? -2) - (a.gain ?? -2) : 0;
      return gainOrder || effortRank(a.effort) - effortRank(b.effort);
    });
    title.textContent = models.get(select.value) + ' · by reasoning effort';
    controls.replaceChildren();
    results.replaceChildren();
    for (const { effort } of pairs) {
      const button = element('button', effort);
      button.type = 'button';
      button.value = effort;
      button.addEventListener('click', () => showEffort(effort));
      controls.append(button);
    }
    for (const { effort, without, withTrace, gain } of ordered) {
      const pair = element('article');
      pair.className = 'bench-pair';
      pair.dataset.effort = effort;
      const shots = element('div');
      shots.className = 'bench-shots';
      shots.append(preview(without, 'Without'), preview(withTrace, 'With trace-mcp'));
      pair.append(
        element('h4', 'Effort: ' + effort),
        qualityBreakdown(without, withTrace, gain),
        shots,
        comparison(models.get(select.value), effort, without, withTrace),
      );
      results.append(pair);
    }
    showEffort(ordered[0]?.effort);
  }

  select.addEventListener('change', render);
  order.addEventListener('change', render);
  render();
  select.closest('.bench-filters').hidden = false;
})();
