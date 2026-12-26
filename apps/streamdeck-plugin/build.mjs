import { Resvg } from "@resvg/resvg-js";
import { build } from "esbuild";
import { rmSync, mkdirSync, writeFileSync, readFileSync, copyFileSync, cpSync } from "node:fs";
import { uuid } from "./src/model.ts";
import { glyph } from "./src/art.ts";

const version = readFileSync("version.txt", "utf8").trim();
if (!/^\d+\.\d+\.\d+\.\d+$/.test(version)) throw Error("Expected a four-part Stream Deck version");
const withProfile = process.argv.includes("--with-profile");
const profileDir = `dist/with-profile/${uuid}.sdPlugin`;
const dir = withProfile ? profileDir : `dist/${uuid}.sdPlugin`;
// Never carry an old export or SDK log into the next package.
rmSync(dir, { recursive: true, force: true });
mkdirSync(dir + "/imgs", { recursive: true });
const write = (name, body) => writeFileSync(dir + "/" + name, body);
await build({
    entryPoints: ["src/plugin.ts"], outfile: dir + "/bin/plugin.mjs",
    bundle: true, platform: "node", target: "node24", format: "esm",
    banner: { js: 'import {createRequire} from "node:module"; const require = createRequire(import.meta.url);' },
});

const licenses = ["@elgato/streamdeck", "@elgato/schemas", "@elgato/utils", "@streamdeck/core", "ws", "zod"]
    .map(pkg => pkg + "\n" + readFileSync("node_modules/" + pkg + "/LICENSE", "utf8"));
licenses.push("sdpi-components\n" + readFileSync("vendor/LICENSE.md", "utf8"));
licenses.push("Lit (lit-html, lit-element, @lit/reactive-element)\n" + readFileSync("vendor/LIT-LICENSE.txt", "utf8"));
write("LICENSE.txt", licenses.join("\n"));
copyFileSync("vendor/sdpi-components.js", dir + "/sdpi-components.js");

await build({
    entryPoints: ["src/inspector.ts"], outfile: dir + "/inspector.js",
    bundle: true, platform: "browser", format: "iife",
});
copyFileSync("inspector.css", dir + "/inspector.css");
function row(id, label) {
    return `<div class="row"><div class="caption">${label}
    ${id === "profile" ? '<button id="refresh" type="button">Refresh</button>' : ""}
    </div><div class="choices" id="${id}" role="radiogroup" aria-label="${label}"></div></div>`;
}
function inspector(name, content, hint) {
    write(name + ".html", `<!doctype html>
<html><head><meta charset="utf-8"><link rel="stylesheet" href="inspector.css">
<script src="sdpi-components.js"></script></head>
<body data-action="${name}">${content}<p>${hint}</p><script src="inspector.js"></script></body></html>`);
}
inspector("profile", row("profileMode", "Mode") + `<div id="fixed-options">${row("profile", "Profile")}</div>
    <div id="cycle-options" hidden><div class="row"><div class="caption">Include<button id="refresh-cycle" type="button">Refresh</button></div>
    <div class="choices" id="cycleSlots" role="group" aria-label="Cycle profiles"></div></div>
    <p id="cycle-hint"></p></div>
    <p id="current-hint" hidden>Shows the active profile. Pressing the key does nothing.</p>` + row("position", "Profile name"),
    "A visible custom title replaces the profile name. Use the T menu for title position and visibility.");
inspector("overlay", row("mode", "Press") + `<div id="visibility-options" hidden>
    <div class="row"><div class="caption">Visibility modes</div>
    <div class="choices" id="visibility" role="group" aria-label="Visibility modes"></div></div>
    <p>Choose at least two modes.</p></div>`, "");
inspector("sensor", row("sensor", "Sensor") + row("display", "Style") + row("color", "Color")
    + `<div id="gauge-options" hidden>${row("gaugeTitle", "Gauge title")}</div><div id="value-position-options">${row("valuePosition", "Key value")}</div><div id="history-options">${row("history", "History")}</div>`
    + `<div class="row">
    <div class="caption" id="scale">Graph</div>
    <div class="limits">
      <label>Bottom<input id="bottom" type="text" inputmode="decimal" autocomplete="off" placeholder="Auto"></label>
      <label>Top<input id="top" type="text" inputmode="decimal" autocomplete="off" placeholder="Auto"></label>
      <button id="auto" type="button">Auto</button>
    </div></div><p id="error" role="status" hidden></p>`, "Press the key or turn the dial to change sensors.");

const actions = [
    ["profile", "Profile Switcher", "Apply a favorite, a saved profile or a preset, or reset to Stock."],
    ["overlay", "Overlay Toggle & Preset Cycler", "Cycle overlay visibility or switch presets."],
    ["sensor", "Live Sensor Readout", "Show a live reading. Press or rotate to change sensors."],
    ["capture", "Benchmark Capture Trigger", "Start or stop an in-game capture."],
];
for (const [name] of actions) {
    const art = glyph(name, "#dedede");
    write("imgs/" + name + ".svg", `<svg xmlns="http://www.w3.org/2000/svg" width="288" height="288" viewBox="-4 -4 108 108">${art}</svg>`);
}
// Same mark as the desktop sidebar. Keep the clip path, remove only the background tile.
const logo = readFileSync("../desktop/icons/src/app-icon.svg", "utf8");
const mark = logo.replace(/(<\/defs>)\s*<rect [^>]+\/>/, "$1")
    .replace("0 0 256 256", "36 34 190 190")
    .replaceAll("url(#mv-grad)", "#DEDEDE");
if (mark.includes("url(#bg-grad)") || !mark.includes("#DEDEDE")) throw Error("Check app icon markup");
write("imgs/logo.svg", mark);
for (const [suffix, width] of [["", 256], ["@2x", 512]]) {
    write("imgs/plugin" + suffix + ".png", new Resvg(logo, { fitTo: { mode: "width", value: width } }).render().asPng());
}
const manifest = {
    UUID: uuid, Name: "Millivolt", Author: "Gimbuhh", Version: version,
    Description: "Control Millivolt profiles, overlays and captures and see live readings.",
    Icon: "imgs/plugin", Category: "Millivolt", CategoryIcon: "imgs/logo",
    SDKVersion: 3, Software: { MinimumVersion: "7.1" }, Nodejs: { Version: "24" },
    OS: [{ Platform: "windows", MinimumVersion: "10" }], CodePath: "bin/plugin.mjs",
    Actions: actions.map(([name, Name, Tooltip]) => ({
        Name, Tooltip, UUID: uuid + "." + name, Icon: "imgs/" + name,
        States: [{ Image: "imgs/" + name, ShowTitle: true, TitleAlignment: "bottom" }],
        ...(name !== "capture" && { PropertyInspectorPath: name + ".html" }),
        ...(name === "sensor" && { Controllers: ["Keypad", "Encoder"],
            Encoder: { layout: "$B1", TriggerDescription: { Rotate: "Change sensor" } } }),
    })),
};
write("manifest.json", JSON.stringify(manifest, null, 2));
if (withProfile || process.argv.includes("--both")) {
    if (!withProfile) {
        rmSync(profileDir, { recursive: true, force: true });
        cpSync(dir, profileDir, { recursive: true });
    }
    copyFileSync("profiles/Millivolt.streamDeckProfile", profileDir + "/Millivolt.streamDeckProfile");
    const Profiles = [{ Name: "Millivolt", DeviceType: 0, AutoInstall: true,
        DontAutoSwitchWhenInstalled: true, Readonly: false }];
    writeFileSync(profileDir + "/manifest.json", JSON.stringify({ ...manifest, Profiles }, null, 2));
}
