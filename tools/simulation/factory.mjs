export function factoryTable(c) {
  const {seed}=c;
  const { anchors, quantum, clock } = c;
  const curve = [];
  const add = (mv, freq) => curve.push({
    mv, mhz: Math.max(curve.at(-1)?.mhz ?? 0, Math.floor(freq / quantum) * quantum),
  });
  const floor = 180 + quantum * (seed % 4);
  const knee = 550 + (seed % 12) * 10;
  for (let mv = 450; mv < 750; mv += 10) {
    add(mv, floor + Math.max(0, mv - knee) * (anchors[0][1] - floor) / (750 - knee));
  }
  for (const [mv, freq] of anchors) add(mv, freq);
  for (let mv = 1010; mv <= 1200; mv += 10) add(mv, clock + 1.5 * (mv - 1000));
  return { gpuName: "Synthetic", gpuPciIds: String(seed), curve };
}
