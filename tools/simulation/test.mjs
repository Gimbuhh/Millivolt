import test from "node:test";
import assert from "node:assert/strict";
import { cases, scenario, machine, response, effective } from "./model.mjs";
import { oracle, evaluate, stats } from "./evaluate.mjs";

const trial = (c, minutes = 1) => ({
  point: [950, c.clock, 0],
  stage: minutes === 5 ? "Verify" : "FindVoltage",
  seconds: minutes === null ? null : minutes * 60,
  bandwidth: false,
});
test("both models cover each category and produce identical input streams on replay", () => {
  const models = [new Set(), new Set()];
  for (let seed = 0; seed < 100; seed++) {
    const c = scenario(seed),
      a = machine(c),
      b = machine(scenario(seed));
    models[c.model].add(c.kind);
    assert.deepEqual(a.input, b.input);
    for (const key of ["floor", "seed", "slope", "kind", "model", "ambient"])
      assert(!(key in a.input));
    if (a.stopped) continue;
    for (let i = 0; i < 3; i++)
      assert.deepEqual(a.observe(trial(c)), b.observe(trial(c)));
    assert.equal(a.elapsed, b.elapsed);
  }
  for (const kinds of models) assert.deepEqual(kinds, new Set(cases));
});
test("stale and misleading hints do not change the underlying device", () => {
  for (const seed of [14, 15]) {
    const c = scenario(seed),
      a = machine(c),
      b = machine({ ...c, history: null });
    assert.equal(a.input.history.driver === c.driver, seed === 15);
    assert.deepEqual(a.observe(trial(c)), b.observe(trial(c)));
  }
});
test("silent memory regression, thermal fault, binning and delayed failures are observable", () => {
  const c = scenario(20);
  assert(
    response(c, [950, c.clock, 2000], 70).bw <
      response(c, [950, c.clock, 1000], 70).bw,
  );
  const h = scenario(24);
  assert.equal(response(h, [900, h.clock, 0], 80).fault, "thermal");
  assert.equal(effective(scenario(12), [900, 2715, 0])[1], 2700);
  const d = scenario(17),
    gpu = machine(d);
  const point = [900, d.clock, 0];
  assert(gpu.observe({ ...trial(d), point }).evidence.Passed);
  assert.equal(gpu.observe({ ...trial(d, 5), point }).cause, "delayed");
  assert.equal(machine(scenario(21)).stopped, true);
});
test("incomplete evidence cannot be promoted or compared", () => {
  const c = scenario(11),
    a = machine(c),
    t = trial(c);
  a.observe(t);
  const row = a.observe(t);
  assert.equal(row.evidence, "Inconclusive");
  const forged = {
    trials: [row],
    status: "finished",
    picks: [{ point: t.point, goals: ["Efficiency"] }],
  };
  assert.throws(() => evaluate(c, oracle(c), forged), /incomplete/);
});
test("exhaustive optima cannot be beaten by any eligible grid member", () => {
  for (const seed of [0, 1, 6, 16, 25, 30, 31, 45]) {
    const c = scenario(seed),
      o = oracle(c);
    assert.equal(
      o.grid.length,
      (c.anchors.length - 1) * 11 * (c.limit ? 7 : 1),
    );
    for (const p of o.grid.filter((q) => o.eligible(q))) {
      assert(o.optima.Efficiency.watts <= p.watts);
      assert(o.optima.Performance.fps >= p.fps);
      if (o.eligible(p, o.budget)) assert(o.optima.Balanced.fps >= p.fps);
    }
  }
});
test("nearest rank p95 and median exclude incomplete runs", () => {
  const c = scenario(0),
    o = oracle(c);
  const rows = Array.from({ length: 21 }, (_, i) =>
    evaluate(c, o, {
      trials: [],
      picks: [],
      status: i ? "stock" : "inconclusive",
      elapsed: i,
    }),
  );
  const s = stats(rows);
  assert.deepEqual(
    [s.median, s.p95, s.worst, s.inconclusive],
    [10.5, 19, 20, 1],
  );
  assert.equal(stats([rows[0]]).median, null);
});

test("repeated measurements distinguish noise from a repeatable gain", () => {
  const c = scenario(6);
  const t = trial(c);
  function sample(kind, memory) {
    const gpu = machine({ ...c, kind });
    const values = Array.from(
      { length: 64 },
      () =>
        gpu.observe({ ...t, point: [950, c.clock, memory] }).evidence.Passed
          .fps,
    );
    const mean = values.reduce((a, b) => a + b) / values.length;
    const variance =
      values.reduce((s, f) => s + (f - mean) ** 2, 0) / (values.length - 1);
    return { mean, cv: Math.sqrt(variance) / mean };
  }
  const base = sample(c.kind, 0);
  assert(base.cv > 0 && base.cv < 0.004);
  assert(sample("noisy sensors", 0).cv > 0.02);
  assert(sample(c.kind, 3000).mean > 1.09 * base.mean);
  assert(Math.abs(sample("memory plateau", 3000).mean / base.mean - 1) < 0.01);
});

test("a hot-only failure is distinct from observed instability", () => {
  const c = { ...scenario(0), floor: 848 };
  const point = [850, c.clock, 0];
  const gpu = machine(c);
  const trials = [
    gpu.observe({ ...trial(c, 5), point }),
    gpu.observe({ ...trial(c, null), point, stage: "Compare" }),
  ];
  const run = {
    trials,
    picks: [{ goals: ["Efficiency"], point }],
    status: "finished",
    elapsed: gpu.elapsed,
  };
  const result = evaluate(c, oracle(c), run).goals.Efficiency;
  assert(result.falseAcceptance && result.hotOnly && !result.observedFault);
});

test("a settled verification away from failures ends after three minutes", () => {
  const c = scenario(0);
  const verify = (settle_early) =>
    machine(c).observe({ ...trial(c, 5), settle_early });
  const full = verify(false),
    early = verify(true);
  assert.equal(full.seconds, 308);
  assert([188, 248].includes(early.seconds));
  assert.deepEqual(early.evidence.Passed.clock_mhz, full.evidence.Passed.clock_mhz);
});
