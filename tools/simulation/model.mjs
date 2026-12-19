// Synthetic units and response functions, never hardware limits.
export const version = 1;
export const cases = [
  "average",
  "excellent",
  "poor",
  "irregular curve",
  "low power",
  "thermal throttle",
  "memory sensitive",
  "memory plateau",
  "intermediate band",
  "background activity",
  "noisy sensors",
  "missing power",
  "driver rounding",
  "driver change",
  "stale history",
  "misleading history",
  "little headroom",
  "delayed fault",
  "transition fault",
  "combined fault",
  "silent memory regression",
  "stock incident",
  "hang",
  "reset",
  "heat fault",
];
function random(seed) {
  let x = seed >>> 0;
  return () => {
    x = (Math.imul(x, 1664525) + 1013904223) >>> 0;
    return x / 4294967296;
  };
}

export function scenario(seed) {
  const rand = random(Math.imul(seed, 0x9e3779b1) ^ 0x56834a);
  const kind = cases[seed % cases.length];
  const clock = 2400 + 30 * Math.floor(rand() * 16);
  const anchors = [];
  for (let mv = 750; mv <= 1000; mv += 25) {
    if (kind === "irregular curve" && mv === 875) continue;
    const loss = (1000 - mv) * (1.2 + rand() * 0.23);
    anchors.push([mv, clock - Math.round(loss)]);
  }
  const floor =
    { excellent: 760, poor: 916, "little headroom": 981 }[kind] ??
    800 + Math.floor(rand() * 86);
  const cap = kind === "low power" ? 223 : 278 + Math.floor(rand() * 45);
  const history =
    kind.includes("history") || kind === "driver change"
      ? {
          driver: kind === "misleading history" ? 2 : 1,
          point: [775, clock + 300, 3000],
          fps: 900,
          watts: 105,
        }
      : null;
  return {
    seed,
    version,
    kind,
    model: Math.floor(seed / cases.length) % 2,
    clock,
    anchors,
    floor,
    cap,
    limit: seed % 13 === 0 ? null : 3000,
    quantum: kind === "driver rounding" ? 60 : 15,
    driver: 2,
    history,
    ambient: 22 + Math.floor(rand() * 8),
    slope: 1.55 + rand() * 0.65,
  };
}

// A continuous voltage-squared power model and a piecewise boost-bin model.
// They share the workload contract but use separate response surfaces.
function continuous(c, [v, f, m], temp) {
  const threshold =
    c.floor + (f - c.clock) / c.slope + Math.max(0, temp - 76) * 1.3;
  const demand = 32 + (258 * (v / 1000) ** 2 * f) / c.clock + m * 0.004;
  const ratio = Math.min(1, c.cap / demand);
  return {
    threshold,
    demand,
    rate: ((560 * f) / c.clock) * ratio ** 0.45,
    bandwidth: 770 + m * 0.05,
  };
}
function bins(c, [v, f, m], temp) {
  const bin = Math.ceil((f - c.clock) / 30);
  const threshold =
    c.floor + bin * 14 + Math.max(0, bin - 5) * 7 + (temp >= 80 ? 9 : 0);
  const demand = 288 - (1000 - v) * 0.39 + bin * 3 + Math.floor(m / 500) * 2;
  const clipped = Math.max(0, Math.ceil((demand - c.cap) / 6));
  return {
    threshold,
    demand,
    rate: 548 + (bin - clipped) * 5.5,
    bandwidth: 735 + 8 * Math.floor(m / 200),
  };
}
export function effective(c, [v, f, m]) {
  return [v, Math.round(f / c.quantum) * c.quantum, m];
}
export function response(c, point, temp) {
  const [v, f, m] = effective(c, point);
  const { threshold, demand, rate, bandwidth } = (c.model ? bins : continuous)(
    c,
    [v, f, m],
    temp,
  );
  const hot =
    c.kind === "thermal throttle" ? Math.max(0, temp - 66) * 0.006 : 0;
  const plateau = c.kind === "memory plateau";
  const corrupt = c.kind === "silent memory regression" && m >= 2000;
  const gain = plateau
    ? 0
    : m * (c.kind === "memory sensitive" ? 0.000035 : 0.000004);
  const watts = Math.min(c.cap, demand) * (1 - hot * 0.5);
  const fps = rate * (1 - hot) * (1 + gain) * (corrupt ? 0.93 : 1);
  const bw = plateau ? (c.model ? 735 : 770) : bandwidth * (corrupt ? 0.76 : 1);
  let fault = v < threshold ? "core" : null;
  if (c.kind === "intermediate band" && v >= 850 && v <= 900)
    fault = "intermediate";
  if (c.kind === "transition fault" && f >= c.clock + 150) fault = "transition";
  if (c.kind === "combined fault" && f >= c.clock + 120 && m >= 2000)
    fault = "combined";
  if (c.kind === "heat fault" && temp >= 70 && v < 925) fault = "thermal";
  if (c.kind === "delayed fault" && v < 925) fault = "delayed";
  return {
    fps,
    low: fps * (m > 1500 && corrupt ? 0.38 : 0.47),
    watts,
    bw,
    fault,
  };
}
export function baseline(c) {
  const point = [1000, c.clock, 0];
  const { fps, watts, low } = response(c, point, 70);
  return { point, fps, watts, low };
}
export function machine(c) {
  const stock = baseline(c);
  const score = { fps: stock.fps, watts: stock.watts, temp_c: 70, one_pct_low_fps: stock.low };
  const input = {
    anchors: c.anchors,
    clock: c.clock,
    limit: c.limit,
    stock: score,
    screen: score,
    driver: c.driver,
    history: c.history,
  };
  const stopped = c.kind === "stock incident";
  let at = stopped ? 12 : 255,
    temp = stopped ? c.ambient : 70,
    fan = false,
    index = 0;
  // Noise depends on settings and stage, never on which policy is calling.
  const visits = new Map();
  function observe(t) {
    const [v, f, m] = effective(c, t.point);
    const key = [v, f, m, t.stage].join("/");
    const visit = visits.get(key) ?? 0;
    visits.set(key, visit + 1);
    const stageKey = [...t.stage].reduce(
      (h, ch) => Math.imul(h ^ ch.charCodeAt(0), 16777619),
      0,
    );
    const rand = random(
      c.seed ^
        Math.imul(v, 7919) ^
        Math.imul(f, 65537) ^
        m ^
        Math.imul(visit, 773) ^
        stageKey,
    );
    // v1.1.0's adapter reports whole minutes, the current one seconds.
    const stress = t.seconds !== undefined ? t.seconds : t.minutes === null ? null : t.minutes * 60;
    const duration = stress === null ? 134 : 8 + stress + (t.bandwidth ? 5 : 0);
    const start = at;
    let cause = null;
    index++;
    // A verification away from failures passes after three minutes when the last minute
    // stayed within 1 °C, as the runner's last two sustained readings must.
    const temps = [];
    for (let s = 1; s <= duration; s++) {
      temps.push(temp);
      // s - 9 stress seconds have completed.
      if (t.settle_early && s - 9 >= 180 && s - 9 < stress && (s - 9) % 60 === 0 &&
        Math.abs(temp - temps[s - 61]) <= 1) break;
      const reading = response(c, t.point, temp);
      if (temp > 73) fan = true;
      if (temp < 64) fan = false;
      const target = c.ambient + reading.watts * (fan ? 0.166 : 0.196);
      temp += (target - temp) / 36;
      at++;
      if (
        index === 2 &&
        [
          "hang",
          "reset",
          "driver change",
          "missing power",
          "background activity",
        ].includes(c.kind) &&
        s === 6 + (c.seed % 19)
      ) {
        cause = c.kind;
        break;
      }
      const delay =
        { delayed: 170, transition: 41, intermediate: 27 }[reading.fault] ?? 9;
      if (reading.fault && s >= delay) {
        cause = reading.fault;
        break;
      }
    }
    const r = response(c, t.point, temp);
    const noise = c.kind === "noisy sensors" ? 0.065 : 0.004;
    const vary = (x) => x * (1 + noise * (2 * rand() - 1));
    const interrupted = [
      "hang",
      "driver change",
      "missing power",
      "background activity",
    ].includes(cause);
    const passed = {
      fps: vary(r.fps),
      one_pct_low_fps: r.low,
      watts: vary(r.watts),
      clock_mhz: f,
      temp_c: Math.round(temp),
    };
    if (t.bandwidth) passed.bandwidth_gbs = vary(r.bw);
    const evidence = cause
      ? interrupted
        ? "Inconclusive"
        : "Unstable"
      : { Passed: passed };
    // The requested length is replaced by the observed seconds.
    const { minutes: _minutes, seconds: _seconds, ...request } = t;
    return {
      ...request,
      effective: [v, f, m],
      evidence,
      cause,
      seconds: at - start,
      at,
      visit,
      fan,
    };
  }
  return {
    input,
    observe,
    stopped,
    get elapsed() {
      return at;
    },
  };
}
