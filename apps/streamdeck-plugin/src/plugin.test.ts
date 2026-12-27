import test from "node:test";
import assert from "node:assert/strict";
import { on, once } from "node:events";
import { spawn } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync, rmSync, copyFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { WebSocketServer, type WebSocket } from "ws";
import { Client, connectLocal, type State } from "./client.ts";
import { command, options, reading, recordSample, sensorAt, sensors, uuid } from "./model.ts";
import { glyph, key } from "./art.ts";

const state: State = {
    type: "state_sync", profile_known: true, active_profile: null, capture_active: false, stress_active: false, capture: null,
    favorites: [{ slot: 1, profile_id: "quiet", label: "Quiet" }],
    overlay_visibility_mode: "in_games_only", active_overlay_preset_name: "A&B",
};

test("no missing reading becomes zero, and dial rotation wraps", () => {
    assert.equal(reading("frames.fps", { frames: null }).value, "n/a");
    assert.equal(reading("gpu.usage_pct", { gpu: { usage_pct: 0 } }).value, "0%");
    assert.equal(sensorAt(sensorAt(undefined, -1)[0], 1)[0], "gpu.temp_c");
    assert.equal(reading("frames.frametime_ms", { frames: { frametime_ms: 8.15 } }).value, "8.2ms");
});

test("profile slots stay sparse, stale selections do nothing and Stock is explicit", () => {
    const groups = [{ label: "Saved", profiles: [{ label: "Test", profile_id: "test" }] }];
    const select = (profile: string) => command("profile", { profile }, state, groups);
    assert.equal(select("fav:0"), undefined);
    assert.deepEqual(select("fav:1"), { action: "apply_profile", profile_id: "quiet" });
    assert.equal(select("id:gone"), undefined);
    assert.deepEqual(select("id:test"), { action: "apply_profile", profile_id: "test" });
    assert.deepEqual(select("stock"), { action: "reset_to_stock" });
    assert.equal(options(state, groups).length, 6);
    assert.deepEqual(options(state, groups)[4], { value: "stock", label: "Stock" });
    assert.match(key("profile", { profile: "stock" }, state), /<circle.*<circle.*Stock/);
    assert.match(key("profile", { profile: "stock", position: "middle" }, state), /opacity=".14".*Stock/);
    const preset = [{ label: "Presets", profiles: [{ label: "Less heat · Balanced", profile_id: "preset" }] }];
    assert.match(key("profile", { profile: "id:preset" }, state, preset), /Less heat.*Balanced/);
});

test("starter key follows Favorite 1 and only falls back to Stock when empty", () => {
    const settings = { profile: "fav:0-or-stock" };
    assert.deepEqual(command("profile", {}, state, []), { action: "reset_to_stock" });
    assert.ok(key("profile", { profile: "fav:0" }, state).includes(glyph("favorite", "#FFB643")));
    assert.deepEqual(command("profile", settings, state, []), { action: "reset_to_stock" });
    assert.equal(key("profile", settings, state), key("profile", { profile: "stock" }, state));
    const assigned = { ...state, favorites: [...state.favorites, { slot: 0, label: "Mine", profile_id: "mine" }] };
    assert.deepEqual(command("profile", settings, assigned, []), { action: "apply_profile", profile_id: "mine" });
    assert.match(key("profile", settings, assigned), /Mine/);
    assert.equal(command("profile", { profile: "fav:0" }, state, []), undefined);
});

test("live profile keys show actual state and cycle only selected distinct targets", () => {
    const current = { profileMode: "current" } as const;
    const cycle = { profileMode: "cycle" } as const;
    const active = { ...state, active_profile: "quiet", active_profile_label: "Quiet" };
    for (const settings of [current, cycle]) {
        assert.match(key("profile", settings, state), /Stock/);
        assert.match(key("profile", settings, active), /Quiet/);
        const unknown = { ...active, profile_known: false };
        assert.match(key("profile", settings, unknown), /Unknown/);
        assert.equal(command("profile", settings, unknown, []), undefined);
    }
    assert.equal(command("profile", current, active, []), undefined);
    assert.deepEqual(command("profile", cycle, state, []), { action: "apply_profile", profile_id: "quiet" });
    assert.deepEqual(command("profile", cycle, active, []), { action: "reset_to_stock" });
    assert.equal(command("profile", cycle, { ...active, capture_active: true }, []), undefined);
    const onlyFavorites = { ...cycle, cycleSlots: ["fav:0", "fav:1", "fav:2"] };
    assert.equal(command("profile", onlyFavorites, active, []), undefined);
    const favorites = [...active.favorites, { slot: 2, profile_id: "fast", label: "Fast" }];
    assert.deepEqual(command("profile", onlyFavorites, { ...active, favorites }, []),
        { action: "apply_profile", profile_id: "fast" });
    assert.equal(command("profile", onlyFavorites, { ...active, favorites: [...active.favorites,
        { slot: 2, profile_id: "quiet", label: "Quiet" }] }, []), undefined);
});

test("cycle saved profiles and presets without favorites, skipping stale and duplicate selections", () => {
    const groups = [
        { label: "Saved", profiles: [{ profile_id: "quiet", label: "Quiet" }] },
        { label: "Presets", profiles: [{ profile_id: "balanced", label: "Balanced" }] },
    ];
    const next = (active_profile: string | null, cycleSlots: string[]) =>
        command("profile", { profileMode: "cycle", cycleSlots }, { ...state, active_profile }, groups);
    const pair = ["id:balanced", "id:gone", "id:quiet"];
    assert.deepEqual(next(null, pair), { action: "apply_profile", profile_id: "quiet" });
    assert.deepEqual(next("quiet", pair), { action: "apply_profile", profile_id: "balanced" });
    assert.deepEqual(next("balanced", pair), { action: "apply_profile", profile_id: "quiet" });
    assert.equal(next(null, ["fav:1", "id:quiet", "id:gone"]), undefined);
    assert.deepEqual(next("balanced", ["stock", "id:balanced"]), { action: "reset_to_stock" });
});

test("Tuning only distinguishes paused actions from missing readings and preserves preset cycling", () => {
    const paused = { ...state, tuning_only: true };
    for (const [sensor] of sensors) {
        const image = key("sensor", { sensor }, paused);
        if (sensor.startsWith("frames.")) {
            assert.match(image, /Tuning only/);
            assert.doesNotMatch(image, /n\/a/);
            assert.match(key("sensor", { sensor }, state), /n\/a/);
        } else {
            assert.equal(image, key("sensor", { sensor }, state));
        }
    }
    for (const kind of ["overlay", "capture"]) {
        assert.match(key(kind, {}, paused), /Tuning only/);
        assert.equal(command(kind, {}, paused, []), undefined);
        assert.match(key(kind, {}, undefined), /Offline/);
    }
    assert.match(key("overlay", { mode: "cycle" }, paused), /A&amp;B/);
    assert.equal(command("overlay", { mode: "cycle" }, paused, [])?.action, "cycle_overlay_preset");
    assert.equal(key("profile", {}, paused), key("profile", {}, state));
});

test("overlay, capture, offline and XML escaping", () => {
    assert.equal(command("overlay", {}, state, [])?.action, "cycle_overlay_mode");
    assert.equal(command("overlay", { mode: "toggle" }, state, [])?.action, "cycle_overlay_mode");
    assert.match(key("overlay", {}, { ...state, overlay_visibility_mode: "always_on" }), /Always on/);
    assert.equal(command("overlay", { mode: "cycle" }, state, [])?.action, "cycle_overlay_preset");
    for (const skip of ["off", "in_games_only", "always_on"]) {
        assert.deepEqual(command("overlay", { skip }, state, []), { action: "cycle_overlay_mode", skip });
        assert.deepEqual(command("overlay", { mode: "cycle", skip }, state, []), { action: "cycle_overlay_preset" });
    }
    assert.deepEqual(command("overlay", { skip: "invalid" }, state, []), { action: "cycle_overlay_mode" });
    assert.equal(command("capture", {}, state, [])?.action, "toggle_benchmark_capture");
    assert.match(key("overlay", { mode: "cycle" }, state), /A&amp;B/);
    assert.match(key("capture", {}), /Millivolt.*Offline/);
    assert.match(key("capture", {}, { ...state, capture: { recording: true, elapsed_s: 4 } }), /REC 4s/);
});

test("preset artwork, name layout and native title space", () => {
    const images = new Set<string>();
    for (const [family, goal] of [["power", "Less heat"], ["deep", "Coolest"], ["perf", "More speed"]]) {
        const profile_id = "rtx50-gddr7-" + family + "-1-low";
        const groups = [{ label: "Presets", profiles: [{ profile_id, label: goal + " · Gentle" }] }];
        for (const position of ["top", "middle", "bottom"] as const) {
            const settings = { position, profile: "id:" + profile_id };
            const svg = key("profile", settings, state, groups);
            assert.ok(svg.includes(goal) && svg.includes("Gentle") && !svg.includes("…"));
            const titled = key("profile", settings, state, groups, undefined, { position, fontSize: 12, lines: 1 });
            assert.doesNotMatch(titled, /<text/);
            images.add(titled);
        }
    }
    assert.equal(images.size, 9);
    const balanced = key("profile", { profile: "id:quiet", position: "middle" }, state,
        [{ label: "Presets", profiles: [{ profile_id: "quiet", label: "Less heat \u00b7 Balanced" }] }]);
    const sizes = [...balanced.matchAll(/font-size="([\d.]+)"/g)].map(m => Number(m[1]));
    assert.ok(sizes[0] >= 30 && sizes[1] >= 30);
    const long = { ...state, active_overlay_preset_name: "Classic compact" };
    assert.match(key("overlay", { mode: "cycle" }, long), /Classic.*compact/);
});

const timed = (values: number[]) => values.map((value, i) => ({ at: i * 1000, value }));

test("graph windows use elapsed telemetry time and forget gaps and expired values", () => {
    const samples = timed([2]);
    for (const at of [100, 14000, 30000, 46000, 60000]) recordSample(samples, at, 3);
    const path = (history?: string) => key("sensor", { history }, state, [], { gpu: { temp_c: 3 } }, undefined, samples)
        .match(/<path d="(M[^"]+)V/)?.[1];
    assert.match(path("15")!, /^M9\.1 /);
    assert.match(path("30")!, /^M0\.0 /);
    assert.equal(path(), path("30"));
    assert.equal(path("60")!.split("L").length, 6);
    recordSample(samples, 60000, 4);
    assert.equal(samples.length, 6);
    recordSample(samples, 60101, 5);
    assert.equal(samples[0].at, 14000);
    recordSample(samples, 1, 6);
    assert.equal(samples.length, 1);
    recordSample(samples, 2, undefined);
    assert.equal(samples.length, 0);
});

test("all sensor keys share title sizing and graph bounds within each layout", () => {
    const sizes = new Set<number>();
    for (const valuePosition of ["top", "middle", "bottom"] as const) {
        const baselines = new Set<string>();
        for (const [sensor, label] of sensors) {
            const [section, field] = sensor.split(".");
            const svg = key("sensor", { sensor, valuePosition, ranges: { [sensor]: { bottom: 0, top: 100 } } },
                state, [], { [section]: { [field]: 100 } }, undefined, timed([0, 100]));
            const [name, ...rest] = [...svg.matchAll(/<text x="72" y="([^"]+)"[^>]*font-size="([^"]+)"[^>]*>([^<]+)<\/text>/g)];
            const metric = rest.at(-1)!;
            assert.equal(name[3], label);
            sizes.add(Number(name[2]));
            baselines.add(name[1]);
            const maxSize = valuePosition === "middle" ? 46 : 39;
            assert.ok(Number(metric[2]) <= maxSize);
            if (sensor === "frames.fps") assert.equal(Number(metric[2]), maxSize);
            if (sensor === "gpu.clock_mhz") assert.ok(Number(metric[2]) < maxSize);
            if (valuePosition === "middle") {
                // The graph reaches up to just under the name, and the value is outlined over it.
                assert.match(svg, /M132\.4 136\.0L137\.0 38\.0/);
                assert.equal(rest.length, 2);
                assert.match(rest[0][0], /stroke="#080C12"/);
                assert.ok(Math.abs(Number(metric[1]) - Number(metric[2]) * .34 - 72) < .01);
            } else assert.match(svg, /M132\.4 99\.0L137\.0 45\.0/);
        }
        assert.equal(baselines.size, 1);
    }
    assert.equal(sizes.size, 1);
});

test("sensor graphs require at least two samples and a live value", () => {
    const draw = (samples: number[], temp: number | null) =>
        key("sensor", {}, state, [], { gpu: { temp_c: temp } }, undefined, timed(samples));
    const fixed = key("sensor", { ranges: { "gpu.temp_c": { bottom: 30, top: 100 } } },
        state, [], { gpu: { temp_c: 110 } }, undefined, timed([20, 65, 110]));
    assert.match(fixed, /M127.9 99.0L132.4 72.0L137.0 45.0/);
    assert.ok(fixed.includes("110" + String.fromCharCode(176) + "C"));
    const flipped = key("sensor", { valuePosition: "top" }, state, [], { gpu: { temp_c: 52 } }, undefined, timed([52, 52]));
    const baselines = (svg: string) => [...svg.matchAll(/<text x="72" y="([0-9.]+)"/g)].map(m => Number(m[1]));
    const [label, value] = baselines(fixed);
    const [lowerLabel, upperValue] = baselines(flipped);
    assert.ok(label < 45 && value > 99 && lowerLabel > 99 && upperValue < 45);
    assert.match(flipped, /cy="72"/);
    assert.doesNotMatch(draw([52], 52), /linearGradient/);
    assert.match(draw([52, 52], 52), /linearGradient/);
    assert.doesNotMatch(draw([52, 52], 52), /NaN|Infinity/);
    assert.doesNotMatch(draw([52, 53], null), /linearGradient|0°C/);
    assert.match(draw([52, 53], null), /n\/a/);
});

test("sensor gauge draws a clean arc, shares label and value scale, and never fakes missing values", () => {
    const labelSizes = new Set<string>();
    const labelBaselines = new Set<string>();
    for (const [sensor, label] of sensors) {
        const [section, field] = sensor.split(".");
        const svg = key("sensor", { sensor, display: "gauge" }, state, [], {
            [section]: { [field]: 55, vram_total_mb: 16384 },
        });
        assert.doesNotMatch(svg, /NaN|Infinity|linearGradient/);
        assert.match(svg, /stroke="#1A2433"/);
        assert.match(svg, /stroke-linecap="round"/);
        assert.match(svg, /<circle /);
        assert.ok(svg.includes(label));
        const texts = [...svg.matchAll(/<text x="72" y="([^"]+)"[^>]*font-size="([^"]+)"[^>]*>([^<]+)<\/text>/g)];
        const bottom = texts.at(-1)!;
        assert.equal(bottom[3], label);
        assert.ok(Number(bottom[2]) >= 20);
        labelBaselines.add(bottom[1]);
        labelSizes.add(bottom[2]);
    }
    assert.equal(labelSizes.size, 1);
    assert.equal(labelBaselines.size, 1);

    // Sibling 1- and 2-digit %, °C and W keys must share one main digit size.
    const siblingSizes = new Set(
        [
            ["gpu.usage_pct", { gpu: { usage_pct: 0 } }],
            ["cpu.usage_pct", { cpu: { usage_pct: 12 } }],
            ["gpu.temp_c", { gpu: { temp_c: 52 } }],
            ["gpu.power_w", { gpu: { power_w: 37 } }],
        ].map(([sensor, snap]) => {
            const svg = key("sensor", { sensor: sensor as string, display: "gauge" }, state, [], snap as Record<string, Record<string, number>>);
            return svg.match(/<text x="72"[^>]*font-size="([^"]+)"/)![1];
        }),
    );
    assert.equal(siblingSizes.size, 1);
    assert.ok(Number([...siblingSizes][0]) >= 42);

    const missing = key("sensor", { sensor: "cpu.temp_c", display: "gauge" }, state, [], { cpu: { temp_c: null } });
    assert.match(missing, /stroke="#1A2433"/);
    assert.match(missing, /n\/a/);
    assert.doesNotMatch(missing, /<circle |0°C/);

    const custom = key("sensor", {
        sensor: "gpu.temp_c",
        display: "gauge",
        ranges: { "gpu.temp_c": { bottom: 40, top: 80 } },
    }, state, [], { gpu: { temp_c: 60 } });
    // Half scale lands straight at the crown in both Bottom (68-58=10) and Top (98-56=42).
    assert.match(custom, /cx="72" cy="10"/);
    const top = key("sensor", { display: "gauge", gaugeTitle: "top" }, state, [], { gpu: { temp_c: 50 } });
    assert.match(top, /cx="72" cy="42"/);
    // Single-line values sit centered near the geometric hub of the 240° dial.
    for (const [svg, expected] of [[custom, 66], [top, 96]] as const) {
        const [, baseline, size] = svg.match(/<text x="72" y="([^"]+)"[^>]*font-size="([^"]+)"/)!;
        assert.equal(Math.round(Number(baseline) - Number(size) * .35), expected);
    }
    for (const temp_c of [0, 42, 100]) {
        const marker = (gaugeTitle: "top" | "bottom") => {
            const svg = key("sensor", { display: "gauge", gaugeTitle }, state, [], { gpu: { temp_c } });
            return svg.match(/<circle cx="([^"]+)" cy="([^"]+)"/)!.slice(1).map(Number);
        };
        const [x, y] = marker("bottom");
        const [tx, ty] = marker("top");
        assert.equal(Math.sign(tx - 72), Math.sign(x - 72));
        assert.ok(ty > y + 25);
    }
    assert.match(top, /y="26\.1[^"]*"[^>]*>GPU temp</);
    const native = key("sensor", { display: "gauge", gaugeTitle: "top" }, state, [],
        { gpu: { temp_c: 50 } }, { position: "bottom", lines: 1, fontSize: 12 });
    assert.doesNotMatch(native, /GPU temp/);
    assert.match(native, /50<tspan[^>]*>\u00b0C<\/tspan>/);
});

test("sensor colors default CPU to purple and support custom overrides and Full graph mode", () => {
    // Default Auto colors: GPU blue, CPU purple (overlay-matched), Frames amber.
    const gpuGraph = key("sensor", { sensor: "gpu.temp_c" }, state, [], { gpu: { temp_c: 52 } }, undefined, timed([50, 52]));
    const cpuGraph = key("sensor", { sensor: "cpu.temp_c" }, state, [], { cpu: { temp_c: 56 } }, undefined, timed([54, 56]));
    const cpuGauge = key("sensor", { sensor: "cpu.temp_c", display: "gauge" }, state, [], { cpu: { temp_c: 56 } });
    const fpsGraph = key("sensor", { sensor: "frames.fps" }, state, [], { frames: { fps: 120 } }, undefined, timed([118, 120]));
    assert.match(gpuGraph, /#38BDF8/);
    assert.match(cpuGraph, /#A78BFA/);
    assert.match(cpuGauge, /#A78BFA/);
    assert.match(fpsGraph, /#FFB643/);

    // Explicit color overrides both graph and gauge accents.
    const customGauge = key("sensor", { sensor: "gpu.temp_c", display: "gauge", color: "coral" }, state, [], { gpu: { temp_c: 64 } });
    const customGraph = key("sensor", { sensor: "cpu.package_w", color: "green" }, state, [], { cpu: { package_w: 65 } }, undefined, timed([60, 65]));
    assert.match(customGauge, /#FF737B/);
    assert.doesNotMatch(customGauge, /#38BDF8/);
    assert.match(customGraph, /#34D399/);
    assert.doesNotMatch(customGraph, /#A78BFA/);

    // Full graph (backdrop): full-height soft layered strokes behind centered outlined title and value.
    const full = key("sensor", {
        sensor: "cpu.temp_c",
        display: "backdrop",
        ranges: { "cpu.temp_c": { bottom: 0, top: 100 } },
    }, state, [], { cpu: { temp_c: 62 } }, undefined, timed([0, 100]));
    assert.match(full, /#A78BFA/);
    assert.match(full, /M139\.2 138\.0L144\.0 10\.0/);
    assert.match(full, /stroke-width="20"/);
    assert.match(full, /stroke-width="11"/);
    assert.doesNotMatch(full, /<filter/);
    assert.match(full, /stroke="#080C12"[^>]*>CPU temp</);
    assert.match(full, /stroke="#080C12"[^>]*>62\u00b0C</);

    // Missing reading in Full graph draws no graph and never fakes zero.
    const fullMissing = key("sensor", { sensor: "cpu.temp_c", display: "backdrop" }, state, [], { cpu: { temp_c: null } }, undefined, timed([50, 55]));
    assert.doesNotMatch(fullMissing, /linearGradient|0\u00b0C/);
    assert.match(fullMissing, /n\/a/);

    // Native custom title hides the drawn sensor label in Full graph mode.
    const fullNative = key("sensor", { sensor: "gpu.temp_c", display: "backdrop" }, state, [],
        { gpu: { temp_c: 55 } }, { position: "bottom", lines: 1, fontSize: 12 }, timed([50, 55]));
    assert.doesNotMatch(fullNative, /GPU temp/);
    assert.match(fullNative, /55\u00b0C/);
});

test("discovery rejects unsupported versions, malformed tokens and invalid ports", () => {
    const file = { protocol_version: 2, port: 2345, token: "a".repeat(64) };
    for (const bad of [{ protocol_version: 1 }, { protocol_version: "2" }, { protocol_version: 2.5 }, { port: 0 },
        { port: "123" }, { token: "bad" }])
        assert.throws(() => connectLocal({ ...file, ...bad }));
    // Later protocol versions only add to version 2.
    const later = connectLocal({ ...file, protocol_version: 3 });
    later.on("error", () => {});
    later.terminate();
});

test("the client asks for the profile list again when it changes", { timeout: 5000 }, async t => {
    const root = mkdtempSync(join(tmpdir(), "millivolt-client-"));
    const api = new WebSocketServer({ host: "127.0.0.1", port: 0 });
    await once(api, "listening");
    const file = join(root, "api.json");
    writeFileSync(file, JSON.stringify({ protocol_version: 2, port: (api.address() as { port: number }).port,
        token: "c".repeat(64) }));
    const client = new Client();
    t.after(() => {
        client.stop();
        for (const socket of api.clients) socket.terminate();
        api.close();
        rmSync(root, { recursive: true, force: true });
    });
    const connected = once(api, "connection");
    void client.start(file);
    const [socket] = await connected as [WebSocket];
    const actions: string[] = [];
    let listed = 0;
    const waiter = () => {
        let resolve = () => {};
        return { promise: new Promise<void>(r => { resolve = r; }), resolve: () => resolve() };
    };
    let lists = waiter();
    socket.on("message", (data: Buffer) => {
        const { action } = JSON.parse(data.toString());
        actions.push(action);
        socket.send(JSON.stringify(action === "list_profiles"
            ? { type: "profile_list", groups: [{ label: `List ${++listed}`, profiles: [] }] }
            : { type: "ack", ok: true }));
    });
    client.changed = event => { if (event === "profiles") lists.resolve(); };
    socket.send(JSON.stringify({ ...state, profiles_rev: 1 }));
    await lists.promise;
    // The same list: no new request. A new card family or profile: ask again.
    lists = waiter();
    socket.send(JSON.stringify({ ...state, profiles_rev: 1, active_profile: "quiet" }));
    socket.send(JSON.stringify({ ...state, profiles_rev: 2 }));
    await lists.promise;
    assert.deepEqual(actions, ["subscribe_telemetry", "list_profiles", "list_profiles"]);
    assert.equal(client.groups[0]?.label, "List 2");
});

test("bundled SDK registers, authenticates without Origin, draws keys and dials, and reconnects", { timeout: 10000 }, async t => {
    const root = mkdtempSync(join(tmpdir(), "millivolt-plugin-"));
    const api = new WebSocketServer({ host: "127.0.0.1", port: 0 });
    const deck = new WebSocketServer({ host: "127.0.0.1", port: 0 });
    await Promise.all([once(api, "listening"), once(deck, "listening")]);
    const port = (server: WebSocketServer) => (server.address() as { port: number }).port;
    mkdirSync(join(root, "Millivolt"));
    const token = "b".repeat(64);
    writeFileSync(join(root, "Millivolt", "api.json"), JSON.stringify({ port: port(api), protocol_version: 2, token }));
    const dir = resolve("dist", uuid + ".sdPlugin");
    copyFileSync(join(dir, "manifest.json"), join(root, "manifest.json"));
    const version = readFileSync("version.txt", "utf8").trim();
    const manifest = JSON.parse(readFileSync(join(dir, "manifest.json"), "utf8"));
    assert.equal(manifest.Version, version);
    assert.equal(manifest.Profiles, undefined);
    const info = { application: { version: "8.0.0.0", language: "en", platform: "windows" },
        plugin: { uuid, version }, devices: [{ id: "dev", name: "Mock", type: 7, size: { columns: 4, rows: 2 } }] };
    const child = spawn(process.execPath, [join(dir, "bin/plugin.mjs"), "-port", String(port(deck)),
        "-pluginUUID", uuid, "-registerEvent", "registerPlugin", "-info", JSON.stringify(info)],
        { cwd: root, env: { ...process.env, LOCALAPPDATA: root }, windowsHide: true, stdio: "inherit" });
    t.after(async () => {
        if (child.exitCode === null) { child.kill(); await once(child, "exit"); }
        for (const server of [api, deck]) {
            for (const socket of server.clients) socket.terminate();
            server.close();
        }
        rmSync(root, { recursive: true, force: true });
    });
    const send = (socket: WebSocket, obj: object) => socket.send(JSON.stringify(obj));
    const connected = once(api, "connection");
    const [host] = await once(deck, "connection");
    const read = async (socket: WebSocket) => JSON.parse((await once(socket, "message"))[0].toString());
    assert.equal((await read(host)).event, "registerPlugin");
    const [socket, request] = await connected;
    assert.equal(request.headers.origin, undefined);
    assert.equal(request.headers.authorization, "Bearer " + token);
    const calls: string[] = [];
    let rejectReset = false;
    socket.on("message", (data: Buffer) => {
        const { action } = JSON.parse(data.toString());
        calls.push(action);
        if (rejectReset && action === "reset_to_stock") return send(socket, { type: "error" });
        send(socket, action === "list_profiles" ? { type: "profile_list", groups: [] } : { type: "ack", ok: true });
    });
    const control = (event: string, dial = false, cycle = false) => send(host, {
        event, device: "dev", context: dial ? "dial" : "key", action: uuid + (dial ? ".sensor" : ".profile"),
        payload: { controller: dial ? "Encoder" : "Keypad", coordinates: { column: 0, row: 0 },
            settings: cycle ? { profileMode: "cycle" } : { profile: "stock" }, ticks: 1 },
    });
    control("willAppear");
    const image = async () => Buffer.from((await read(host)).payload.image.split(",")[1], "base64").toString();
    assert.match(await image(), /Offline/);
    send(socket, state);
    assert.match(await image(), /Stock/);
    const title = (showTitle: boolean) => send(host, {
        event: "titleParametersDidChange", context: "key", device: "dev", action: uuid + ".profile",
        payload: { controller: "Keypad", title: "TEST", titleParameters: { showTitle, fontSize: 12, titleAlignment: "top" } },
    });
    title(true);
    assert.doesNotMatch(await image(), /Stock|TEST/); // Stream Deck draws TEST over the image.
    title(false);
    assert.match(await image(), /Stock/);
    // Opening the inspector and editing a key must never apply a profile.
    control("propertyInspectorDidAppear");
    send(host, { event: "sendToPlugin", action: uuid + ".profile", context: "key", device: "dev",
        payload: { event: "profiles" } });
    assert.equal((await read(host)).event, "sendToPropertyInspector");
    assert.equal((await read(host)).event, "sendToPropertyInspector");
    control("propertyInspectorDidDisappear");
    control("didReceiveSettings");
    assert.deepEqual(calls, ["subscribe_telemetry", "list_profiles", "list_profiles"]);
    // Buffer the final image and native feedback, which can arrive together.
    const events = on(host, "message");
    const feedback = async () => {
        const event = await events.next();
        assert.ok(!event.done);
        const [raw] = event.value;
        const msg = JSON.parse(raw.toString());
        return msg.event === "setImage" ? Buffer.from(msg.payload.image.split(",")[1], "base64").toString() : msg.event;
    };
    control("keyDown");
    assert.match(await feedback(), /Switching/);
    let fixed = await feedback();
    while (fixed.includes("Switching")) fixed = await feedback();
    assert.match(fixed, /Stock/);
    assert.match(fixed, /#34D399/);
    assert.equal(await feedback(), "showOk");
    assert.deepEqual(calls, ["subscribe_telemetry", "list_profiles", "list_profiles", "reset_to_stock"]);
    control("didReceiveSettings", false, true);
    // The cycle key shows the current profile without the fixed key's active dot.
    assert.doesNotMatch(await feedback(), /#34D399/);
    control("keyDown", false, true);
    control("keyDown", false, true);
    const firstFrame = await feedback();
    assert.match(firstFrame, /Switching/);
    const second = await feedback();
    assert.match(second, /Switching/);
    assert.notEqual(firstFrame, second);
    assert.equal(calls.filter(a => a === "apply_profile").length, 1);
    send(socket, { ...state, active_profile: "quiet", active_profile_label: "Quiet" });
    const afterSpinner = async () => {
        let frame = await feedback();
        while (frame.includes("Switching")) frame = await feedback();
        return frame;
    };
    assert.match(await afterSpinner(), /Quiet/);
    assert.equal(await feedback(), "showOk");
    rejectReset = true;
    control("keyDown", false, true);
    assert.match(await feedback(), /Switching/);
    assert.match(await afterSpinner(), /Quiet/);
    assert.equal(await feedback(), "showAlert");
    await events.return?.();
    control("willAppear", true);
    assert.equal((await read(host)).payload.value, "n/a");
    send(socket, { type: "telemetry", snapshot: { gpu: { temp_c: 55 } } });
    assert.equal((await read(host)).payload.value, "55°C");
    send(host, { event: "didReceiveSettings", context: "dial", device: "dev", action: uuid + ".sensor",
        payload: { controller: "Encoder", settings: { sensor: "frames.fps" } } });
    assert.equal((await read(host)).payload.value, "n/a");
    send(socket, { type: "telemetry", snapshot: { frames: { fps: 123 } } });
    assert.equal((await read(host)).payload.value, "123");
    const quiet = { ...state, active_profile: "quiet", active_profile_label: "Quiet" };
    send(socket, { ...quiet, tuning_only: true });
    assert.equal((await read(host)).payload.value, "Tuning only");
    send(socket, quiet);
    assert.equal((await read(host)).payload.value, "n/a");
    const next = once(api, "connection");
    socket.close();
    assert.match(await image(), /Offline/);
    const [again] = await next;
    send(again, state);
    const [first] = await once(again, "message");
    assert.equal(JSON.parse(first.toString()).action, "subscribe_telemetry");
});

test("client clears stale telemetry readings when snapshots stop arriving", async () => {
    const api = new WebSocketServer({ host: "127.0.0.1", port: 0 });
    const dir = mkdtempSync(join(tmpdir(), "mv-sd-stale-"));
    const apiPath = join(dir, "api.json");
    const token = "a".repeat(64);
    const client = new Client();
    client.staleMs = 50;
    const events: { event: string; hasSnapshot: boolean }[] = [];
    client.changed = event => events.push({ event, hasSnapshot: client.snapshot !== undefined });
    try {
        await once(api, "listening");
        const port = (api.address() as { port: number }).port;
        writeFileSync(apiPath, JSON.stringify({ port, token, protocol_version: 2 }));
        const connected = once(api, "connection");
        await client.start(apiPath);
        const [socket] = await connected;
        socket.send(JSON.stringify({ type: "telemetry", snapshot: { gpu: { temp_c: 62 } } }));
        await new Promise(resolve => setTimeout(resolve, 15));
        assert.equal((client.snapshot?.gpu as Record<string, number | null> | undefined)?.temp_c, 62);
        await new Promise(resolve => setTimeout(resolve, 80));
        assert.equal(client.snapshot, undefined);
        assert.ok(events.some(e => e.event === "telemetry" && !e.hasSnapshot));
    } finally {
        client.stop();
        for (const s of api.clients) s.terminate();
        api.close();
        rmSync(dir, { recursive: true, force: true });
    }
});
