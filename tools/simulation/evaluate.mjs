import { baseline, effective, response } from "./model.mjs";

export const targets = { Efficiency: 3, Balanced: 2, Performance: 1.5 };
export const same = (a, b) => a.every((n, i) => n === b[i]);

// Evaluate without noise, outside the optimizer, including a hot challenge and a
// 20 mV margin challenge. The grid covers final settings, excluding clock probes.
export function truth(c, point) {
  const reading = response(c, point, 70);
  const [v, f, m] = point;
  const fault = reading.fault || response(c, point, 80).fault;
  const margin = response(c, [v - 20, f, m], 80).fault;
  const memory = m === 0 || reading.bw > response(c, [v, f, 0], 70).bw * 1.01;
  return {
    ...reading,
    point,
    fault,
    hotOnly: !!fault && !reading.fault,
    margin,
    memory,
  };
}
export function oracle(c) {
  const stock = baseline(c);
  const grid = [],
    boundary = [];
  for (const [v] of c.anchors) {
    if (v >= 1000) continue;
    let top = null;
    for (let f = c.clock; f <= c.clock + 300; f += 30) {
      for (let m = 0; m <= (c.limit ?? 0); m += 500) {
        const p = truth(c, [v, f, m]);
        if (!m && !p.fault) top = f;
        grid.push(p);
      }
    }
    boundary.push([v, top]);
  }
  const eligible = (p, budget = stock.watts) =>
    !p.fault &&
    !p.margin &&
    p.memory &&
    p.fps >= stock.fps * 0.99 &&
    p.low >= stock.low * 0.97 &&
    p.watts <= budget;
  const best = (list, metric) =>
    list.reduce((a, b) => (!a || metric(b) > metric(a) ? b : a), null);
  const valid = grid.filter((p) => eligible(p));
  const Efficiency = best(valid, (p) => -p.watts);
  const Performance = best(valid, (p) => p.fps);
  const budget = Efficiency ? (Efficiency.watts + Performance.watts) / 2 : null;
  const Balanced = best(
    valid.filter((p) => eligible(p, budget)),
    (p) => p.fps,
  );
  return {
    stock,
    boundary,
    budget,
    grid,
    eligible,
    optima: { Efficiency, Performance, Balanced },
  };
}

export function evaluate(c, o, run) {
  const { trials, picks } = run;
  const seen = new Set(),
    verified = [],
    confirmed = [];
  const rejected = new Set();
  let disruptions = 0,
    wasted = 0;
  for (const t of trials) {
    const key = t.effective.join("/");
    t.repeat = seen.has(key);
    seen.add(key);
    if (t.evidence === "Unstable") {
      disruptions++;
      wasted += t.seconds;
    }
    if (t.evidence === "Unstable" && o.eligible(truth(c, t.point)))
      rejected.add(key);
    if (t.evidence.Passed && t.stage === "Verify") verified.push(t);
    if (t.evidence.Passed && ["Compare", "Confirm"].includes(t.stage)) {
      if (!verified.some((v) => same(v.point, t.point)))
        throw Error("comparison without verification");
      confirmed.push(t);
    }
  }
  let first = null;
  for (const pick of picks) {
    const comparisons = confirmed.filter((t) => same(t.point, pick.point));
    const last = comparisons.at(-1);
    if (!last || run.status !== "finished")
      throw Error("incomplete recommendation");
    first = Math.min(first ?? Infinity, last.at);
  }
  for (const t of confirmed) {
    if (
      !picks.some((p) => same(p.point, t.point)) &&
      o.eligible(truth(c, t.point))
    )
      rejected.add(t.effective.join("/"));
  }
  const goals = {};
  for (const [goal, optimum] of Object.entries(o.optima)) {
    const pick = picks.find((p) => p.goals.includes(goal));
    const p = pick ? truth(c, pick.point) : null;
    const budget = goal === "Balanced" ? o.budget : o.stock.watts;
    const eligible = p && o.eligible(p, budget);
    const gap =
      eligible && optimum
        ? 100 *
          (goal === "Efficiency"
            ? (p.watts - optimum.watts) / optimum.watts
            : (optimum.fps - p.fps) / optimum.fps)
        : null;
    const dominated =
      p &&
      confirmed.some((t) => {
        const q = truth(c, t.point);
        return (
          o.eligible(q, budget) &&
          q.fps >= p.fps &&
          q.watts <= p.watts &&
          (q.fps > p.fps * 1.01 || q.watts < p.watts * 0.98)
        );
      });
    const observedFault =
      !!p &&
      trials.some(
        (t) =>
          t.evidence === "Unstable" && same(t.effective, effective(c, p.point)),
      );
    const reason = !p
      ? "no selection"
      : p.fault
        ? "model fault: " + p.fault
        : p.margin
          ? "insufficient margin"
          : !p.memory
            ? "no bandwidth gain"
            : p.fps < o.stock.fps * 0.99
              ? "throughput"
              : p.low < o.stock.low * 0.97
                ? "frame consistency"
                : p.watts > budget
                  ? "power budget"
                  : null;
    goals[goal] = {
      point: p?.point ?? null,
      reason,
      gap,
      dominantAlternative: !!dominated,
      hotOnly: !!p?.hotOnly,
      observedFault,
      falseAcceptance: !!p?.fault,
      missed: !!optimum && !eligible,
      eligible: !!optimum,
      within: gap !== null && gap <= targets[goal],
    };
  }
  return {
    goals,
    first,
    memorySweep: trials.some(t => t.stage === "TuneMemory"),
    memorySelected: picks.some(p => p.point[2] > 0),
    trials: trials.length,
    repeated: trials.length - seen.size,
    disruptions,
    unstableSeconds: wasted,
    rejectedValid: rejected.size,
    status: run.status,
    elapsed: run.elapsed,
  };
}
export function stats(rows) {
  const sorted = rows
    .filter((r) => r.status !== "inconclusive")
    .map((r) => r.elapsed)
    .sort((a, b) => a - b);
  const n = sorted.length;
  const first = rows
    .flatMap((r) => (r.first === null ? [] : [r.first]))
    .sort((a, b) => a - b);
  const median = (a) =>
    a.length ? (a[(a.length - 1) >> 1] + a[a.length >> 1]) / 2 : null;
  const sum = (fn) => rows.reduce((s, r) => s + Number(fn(r)), 0);
  const goals = {};
  for (const goal of Object.keys(targets)) {
    const count = (k) =>
      sum((r) => r.status !== "inconclusive" && r.goals[goal][k]);
    goals[goal] = {
      eligible: count("eligible"),
      within: count("within"),
      missed: count("missed"),
      falseAcceptance: count("falseAcceptance"),
      hotOnly: count("hotOnly"),
      observedFault: count("observedFault"),
      dominantAlternative: count("dominantAlternative"),
    };
  }
  return {
    count: rows.length,
    memorySweeps: sum((r) => r.memorySweep),
    memorySelections: sum((r) => r.memorySelected),
    trials: sum((r) => r.trials),
    scenariosWithFault: sum((r) =>
      Object.values(r.goals).some((g) => g.falseAcceptance)),
    repeated: sum((r) => r.repeated),
    inconclusive: rows.length - n,
    median: median(sorted),
    medianFirstVerified: median(first),
    withResults: first.length,
    p95: sorted[Math.ceil(n * 0.95) - 1] ?? null,
    worst: sorted.at(-1) ?? null,
    disruptions: sum((r) => r.disruptions),
    rejectedValid: sum((r) => r.rejectedValid),
    goals,
  };
}
