import { factoryTable } from "./factory.mjs";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { createHash } from "node:crypto";
import {
  readFileSync,
  writeFileSync,
  openSync,
  writeSync,
  closeSync,
} from "node:fs";
import { strict as assert } from "node:assert";
import { scenario, machine, version } from "./model.mjs";
import { oracle, evaluate, stats, same } from "./evaluate.mjs";

const [suite, focus, ref, head, ...flags] = process.argv.slice(2);
const count = { development: 100, regression: 1000, calibration: 8000, release: 10000 }[suite];
const root = "target/simulation",
  dir = root + "/" + suite;
const read = (file) => readFileSync(file, "utf8").replace(/^\uFEFF/, "");
const digest = (data) => createHash("sha256").update(data).digest("hex");
const write = (name, data) =>
  writeFileSync(dir + "/" + name, JSON.stringify(data, null, 2));
function policy(side, revision) {
  const target = side === "frozen" ? root + "/frozen" : "target";
  const exe = target + "/debug/examples/search_adapter.exe";
  const proc = spawn(exe, [], {
    stdio: ["pipe", "pipe", "inherit"],
    windowsHide: true,
  });
  const lines = createInterface({ input: proc.stdout })[Symbol.asyncIterator]();
  return {
    id: { side, revision, sha256: digest(readFileSync(exe)) },
    async ask(input) {
      proc.stdin.write(JSON.stringify(input) + "\n");
      const line = await lines.next();
      if (line.done) throw Error(side + " adapter terminated");
      return JSON.parse(line.value);
    },
    close() {
      proc.stdin.end();
    },
  };
}
function searchTable(c) {
  const table = factoryTable(c);
  // Match the first supported sustained bin at the model's Stock voltage.
  for (const p of table.curve) if (p.mv >= 1000)
    p.mhz = Math.max(p.mhz, Math.ceil(c.clock / c.quantum) * c.quantum);
  return table;
}
// The current adapter runs the default search, the v1.1.0 rules with --parity, or the
// development-only Adaptive search with --adaptive.
const adaptive = flags.includes("--adaptive"),
  parity = flags.includes("--parity");
async function run(adapter, c, hint = null, memory_hint = null) {
  const gpu = machine(c),
    trials = [];
  let next = gpu.stopped
    ? { status: "inconclusive", cause: "stock incident", picks: [] }
    : await adapter.ask(parity ? { ...gpu.input, legacy: true } : {
      ...gpu.input, reference: adaptive ? searchTable(c) : null,
      hint, memory_hint,
    });
  while (!next.status) {
    assert(trials.length < 256, "non-terminating search at " + c.seed);
    const trial = gpu.observe(next);
    trials.push(trial);
    next = await adapter.ask(trial.evidence);
    if (trial.evidence === "Inconclusive")
      assert.equal(next.status, "inconclusive");
  }
  return { ...next, trials, elapsed: gpu.elapsed };
}
function recordedPoint(profile) {
  const { curve, memory } = profile;
  assert.equal(curve.kind, "custom");
  assert(["stock", "offset_mhz"].includes(memory.kind));
  return [curve.max_mv, curve.mhz_at_max, memory.value ?? 0];
}
async function historical(adapter, trace, adaptive = false) {
  // A version 4 checkpoint replays with the rules it was written under.
  // A divergent request has no evidence. Stop before handing it any measurement.
  const { checkpoint, revision } = trace;
  const { device, baseline, history } = checkpoint;
  assert.equal(revision, ref);
  assert(
    checkpoint.version === 4 &&
      !checkpoint.pending &&
      !baseline.improve &&
      baseline.goals.join("/") === "Balanced/Efficiency/Performance",
  );
  let t = await adapter.ask({
    legacy: !adaptive,
    reference: adaptive ? device.reference : null,
    anchors: device.reference.curve.map((p) => [p.mv, p.mhz]),
    clock: baseline.sustained_mhz,
    limit: device.memory_limit,
    stock: baseline.stock,
    screen: baseline.screen,
  });
  // Even an identical cap has a different intermediate curve in Adaptive V1.
  if (adaptive) {
    if (!t.status) {
      const end = await adapter.ask("Inconclusive");
      assert.equal(end.status, "inconclusive");
    }
    return { status: t.status ?? "unmeasured curve", first: t.point, index: 0 };
  }
  for (const [i, event] of history.entries()) {
    assert(event.Completed, "interrupted history has no measured outcome");
    const [trial, evidence] = event.Completed;
    if (
      t.status ||
      t.stage !== trial.stage ||
      t.goal !== trial.goal ||
      !same(t.point, recordedPoint(trial.profile))
    )
      return { status: "unmeasured request", index: i };
    t = await adapter.ask(evidence);
  }
  if (!t.status) return { status: "unmeasured request", index: history.length };
  const picks = (trace.results ?? []).map((r) => ({
    goals: r.goals,
    point: recordedPoint(r.profile),
  }));
  return {
    status: t.status,
    trials: history.length,
    matched:
      t.status === (trace.results ? "finished" : "stock") &&
      JSON.stringify(t.picks.map(({ goals, point }) => ({ goals, point }))) ===
        JSON.stringify(picks),
  };
}

const adapters = [policy("frozen", ref), policy("current", head)];
const report = {
  suite,
  version,
  policies: adapters.map((a) => a.id),
  splits: {},
  differences: 0,
  harness: digest(
    ["model", "evaluate", "run", "factory"]
      .map((name) => read("tools/simulation/" + name + ".mjs"))
      .join(""),
  ),
};
const examples = [];
const dataFile = openSync(dir + "/trials.jsonl", "w");
const rowsFile = openSync(dir + "/scores.jsonl", "w");
try {
  const splits = { development: [[], [], []], heldOut: [[], [], []] };
  const worst = new Map();
  async function compare(seed, save) {
    const c = scenario(seed),
      o = oracle(c);
    const runs = await Promise.all(adapters.map((a) => run(a, c)));
    const prior = runs[1].picks.find(p => p.goals.includes("Efficiency"));
    // Only the Adaptive search takes starting points from history.
    const hint = !adaptive ? null : c.history
      ? (c.history.driver === c.driver ? c.history.point[0] : null)
      : prior?.point[0] ?? null;
    const performance = runs[1].picks.find(p => p.goals.includes("Performance"));
    const memoryHint = adaptive && !c.history && performance?.measured.stock_memory_gbs
      ? performance.point[2] : null;
    const repeat = hint === null && memoryHint === null ? runs[1]
      : await run(adapters[1], c, hint, memoryHint);
    const currentRuns = repeat === runs[1] ? [runs[1]] : [runs[1], repeat];
    for (const result of currentRuns) {
      // Every result passed a verification at its own settings.
      for (const { point } of result.picks)
        assert(result.trials.some(t => t.stage === "Verify" && same(t.point, point) &&
          t.evidence.Passed), "unverified result at seed " + seed);
      for (const t of result.trials)
        if (t.settle_early)
          assert(!result.trials.some(f => f.evidence === "Unstable" &&
            f.point[1] + 60 >= t.point[1] && f.point[0] + 50 > t.point[0] &&
            result.trials.indexOf(f) < result.trials.indexOf(t)),
          "early pass next to a failure at seed " + seed);
    }
    if (adaptive) {
      for (const result of currentRuns) {
        for (const {point, measured} of result.picks) {
          if (!point[2]) continue;
          const verified = result.trials.find(t => t.stage === "Verify" &&
            same(t.point, point) && t.bandwidth && t.evidence.Passed);
          const baseline = result.trials.find(t => t.stage === "TuneMemory" &&
            same(t.point, [point[0], point[1], 0]) && t.evidence.Passed);
          assert(baseline, "missing Stock memory measurement on selected core");
          assert(Math.abs(measured.stock_memory_gbs - baseline.evidence.Passed.bandwidth_gbs) < 1e-9);
          assert(verified, "missing combined verification");
          assert(Math.abs(measured.bandwidth_gbs - verified.evidence.Passed.bandwidth_gbs) < 1e-9);
          assert(measured.bandwidth_gbs > 1.01 * measured.stock_memory_gbs);
          assert.notEqual(c.kind, "memory plateau");
          if (c.kind === "silent memory regression") assert(point[2] < 2000);
        }
      }
    }
    const scores = runs.map((r) => evaluate(c, o, r));
    scores.push(repeat === runs[1] ? scores[1] : evaluate(c, o, repeat));
    const split = seed >= 8000 ? "heldOut" : "development";
    // v1.1.0 results carry no 1% low and no early-pass flag; the observed seconds and every
    // other measurement still compare.
    const trace = (r) => JSON.stringify(r, (k, v) =>
      ["settle_early", "one_pct_low_fps"].includes(k) ? undefined : v);
    const identical = trace(runs[0]) === trace(runs[1]);
    if (save) {
      if (!identical) report.differences++;
      if (parity)
        assert(identical, "policy divergence at seed " + seed);
      scores.forEach((s, i) => splits[split][i].push(s));
      writeSync(
        dataFile,
        JSON.stringify({
          seed,
          split,
          scenario: c,
          input: machine(c).input,
          runs, hint, memoryHint, repeat: repeat === runs[1] ? null : repeat,
        }) + "\n",
      );
      writeSync(
        rowsFile,
        JSON.stringify({ seed, split, scores, optima: o.optima }) + "\n",
      );
      for (const [goal, result] of Object.entries(scores[1].goals)) {
        const key = split + " " + goal;
        if (
          result.gap !== null &&
          result.gap > (worst.get(key)?.gap ?? -Infinity)
        )
          worst.set(key, {
            seed,
            kind: c.kind,
            gap: result.gap,
            selected: result.point,
            optimum: o.optima[goal].point,
          });
      }
    }
    if (seed < 50 || seed === Number(focus)) {
      const { stock, boundary, budget, optima } = o;
      const data = {
        scenario: c,
        runs,
        scores,
        stock,
        boundary,
        budget,
        optima,
        policies: report.policies,
      };
      examples.push(data);
      if (seed === Number(focus)) write("scenario.json", data);
    }
  }
  for (let seed = 0; seed < count; seed++) await compare(seed, true);
  if (Number(focus) >= count) await compare(Number(focus), false);
  const html = read("tools/simulation/viewer.html").replace("__M2_DATA__", () =>
    JSON.stringify({ examples, focus: Number(focus) }).replaceAll(
      "<",
      "\\u003c",
    ),
  );
  writeFileSync(dir + "/replay.html", html);
  for (const [key, [a, b, h]] of Object.entries(splits)) {
    if (!a.length) continue;
    const frozen = stats(a),
      current = stats(b);
    assert(
      frozen.withResults > 0 && frozen.inconclusive > 0,
      "missing terminal-state coverage",
    );
    const paired = a
      .flatMap((r, i) =>
        r.status === "inconclusive" || b[i].status === "inconclusive"
          ? []
          : [(1 - b[i].elapsed / r.elapsed) * 100],
      )
      .sort((x, y) => x - y);
    // Incident injection depends on reaching a trial. Compare the same completed
    // scenarios across all three policies as well as reporting every run.
    const shared = (_, i) =>
      [a[i], b[i], h[i]].every((r) => r.status !== "inconclusive");
    report.splits[key] = {
      matched: {
        frozen: stats(a.filter(shared)),
        current: stats(b.filter(shared)),
        assisted: stats(h.filter(shared)),
      },
      frozen,
      current,
      assisted: stats(h),
      pairedCount: paired.length,
      medianReductionPct:
        current.median === null
          ? null
          : 100 * (1 - current.median / frozen.median),
      p95DeltaSeconds: current.p95 === null ? null : current.p95 - frozen.p95,
      pairedReductionQuartiles: paired.length
        ? [0.25, 0.5, 0.75].map((p) => paired[Math.ceil(p * paired.length) - 1])
        : null,
    };
  }
  report.outliers = Object.fromEntries(worst);
  if (flags.includes("--trace")) {
    const trace = JSON.parse(read(flags[flags.indexOf("--trace") + 1]));
    report.history = await Promise.all(
      adapters.map((a) => historical(a, trace)),
    );
    assert(report.history.every(r => r.matched), "legacy replay mismatch");
    report.adaptiveHistory = await historical(adapters[1], trace, true);
  }
  write("summary.json", report);
  console.log(JSON.stringify(report.splits));
  console.log("Different traces:", report.differences);
  if (!parity) {
    for (const { frozen, current, assisted } of Object.values(report.splits)
      .flatMap((split) => [split, split.matched])) {
      for (const policy of [current, assisted]) {
        assert(policy.median < frozen.median, "no reduction in median duration");
        assert(policy.p95 <= frozen.p95, "longer p95 duration");
        assert(policy.memorySelections > 0, "missing positive memory results");
        for (const [goal, g] of Object.entries(policy.goals)) {
          const base = frozen.goals[goal];
          assert.equal(g.observedFault, 0, goal + " returned a known failure");
          assert(g.falseAcceptance <= base.falseAcceptance, goal + " instability regression");
          assert(g.within >= base.within, goal + " quality regression");
          // Coverage may swing by measurement noise: at most 1% of eligible scenarios.
          assert(g.eligible - g.missed >= base.eligible - base.missed - Math.floor(base.eligible / 100),
            goal + " coverage regression");
        }
      }
    }
  }
} finally {
  closeSync(dataFile);
  closeSync(rowsFile);
  adapters.forEach((a) => a.close());
}
