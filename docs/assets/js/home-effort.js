(() => {
  const runs = JSON.parse(document.getElementById('bench-nokia-pairs').textContent);
  const deepseekNode = document.getElementById('bench-nokia-deepseek');
  if (deepseekNode) {
    try {
      const extra = JSON.parse(deepseekNode.textContent);
      const extraRuns = Array.isArray(extra) ? extra : extra?.runs;
      if (Array.isArray(extraRuns)) runs.push(...extraRuns);
    } catch {
      // Unrendered Liquid placeholder in a static preview: keep the existing models.
    }
  }
  const select = document.getElementById('bench-nokia-model');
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
    if (run?.known != null) {
      side.title = `Known values: n=${run.known} of ${run.total} runs`;
    }
    if (run?.status !== 'ok' || (!run.demo && !run.image)) {
      const failed = element(
        'div',
        run?.status === 'failed' ? 'Failed · no demo' : 'No verified demo',
      );
      failed.className = 'bench-failed';
      side.append(failed);
      return side;
    }
    const image = element('img');
    image.alt = run.demo
      ? `Play ${run.label}, ${run.effort} effort, ${run.arm} trace-mcp`
      : `${run.label}, ${run.effort} effort, ${run.arm} trace-mcp screenshot`;
    image.loading = 'lazy';
    image.src = run.image;
    if (run.demo) {
      const link = element('a');
      link.href = run.demo;
      link.append(image);
      side.append(link);
    } else {
      side.append(image);
    }
    return side;
  }

  function format(key, value, empty = 'local', precise = false) {
    if (value == null) return empty;
    if (key === 'cost_usd') {
      if (precise) return '$' + value.toFixed(value < 0.01 ? 4 : 3);
      return '$' + value.toFixed(value < 0.01 ? 4 : value < 0.1 ? 3 : 2);
    }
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
    const aggregated = without?.known != null || withTrace?.known != null;
    for (const [label, key] of [
      ['Generation', 'output_tokens'],
      ['Prefill', 'prefill_tokens'],
      ['Cost', 'cost_usd'],
    ]) {
      const row = body.insertRow();
      row.append(element('th', label));
      for (const run of [without, withTrace]) {
        const cell = row.insertCell();
        cell.textContent = run
          ? format(key, run[key], aggregated ? '—' : undefined, aggregated)
          : '—';
        if (run?.[key] != null) cell.title = String(run[key]);
      }
      const change = row.insertCell();
      if (
        without?.status !== 'ok' ||
        withTrace?.status !== 'ok' ||
        without[key] == null ||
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
    if (run?.passed != null && run?.total != null) return `${run.passed}/${run.total}`;
    if (run?.status === 'ok') return 'Passed';
    if (run?.status === 'failed') return 'Failed';
    return 'Unknown';
  }

  function validationGain(without, withTrace) {
    if (without?.passed != null && withTrace?.passed != null) {
      return Math.sign(withTrace.passed - without.passed);
    }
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

  const MONTHS = [
    'Jan',
    'Feb',
    'Mar',
    'Apr',
    'May',
    'Jun',
    'Jul',
    'Aug',
    'Sep',
    'Oct',
    'Nov',
    'Dec',
  ];

  function cohortLabel(cohort) {
    const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(cohort ?? '');
    if (!match) return cohort;
    return `${Number(match[3])} ${MONTHS[Number(match[2]) - 1]} ${match[1]}`;
  }

  function knownNote(without, withTrace) {
    if (without?.known == null && withTrace?.known == null) return null;
    const note = element(
      'p',
      `Known values: n=${without?.known ?? 0} without, n=${withTrace?.known ?? 0} with (of ${without?.total ?? withTrace?.total ?? 3} runs each).`,
    );
    const cohort = without?.cohort ?? withTrace?.cohort;
    if (cohort) note.textContent += ` Cohort: ${cohortLabel(cohort)}.`;
    const detail = without?.known_note ?? withTrace?.known_note;
    if (detail) note.textContent += ` ${detail}.`;
    note.className = 'bench-caption bench-known';
    return note;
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
    controls.replaceChildren();
    results.replaceChildren();
    for (const { effort } of pairs) {
      const button = element('button', effort);
      button.type = 'button';
      button.value = effort;
      button.addEventListener('click', () => showEffort(effort));
      controls.append(button);
    }
    for (const { effort, without, withTrace, gain } of pairs) {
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
      const note = knownNote(without, withTrace);
      if (note) pair.append(note);
      results.append(pair);
    }
    showEffort(pairs[0]?.effort);
  }

  select.addEventListener('change', render);
  render();
  select.closest('.bench-filters').hidden = false;
})();
