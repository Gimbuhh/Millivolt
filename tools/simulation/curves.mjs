// Expand the sparse M2 search model into synthetic factory tables for M5.
// Retain irregular anchor spacing. Quantize clocks and remove simulated
// measurement noise before handing the table to the strict reference reader.
import { factoryTable } from "./factory.mjs";
import { scenario } from "./model.mjs";
const count = { development: 100, regression: 1000, calibration: 8000, release: 10000 }[process.argv[2]];
if (!count) throw new Error("Specify a simulation suite");
for (let seed = 0; seed < count; seed++) {
  console.log(JSON.stringify(factoryTable(scenario(seed))));
}
