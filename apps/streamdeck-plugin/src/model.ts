import type { Command, Group, Snapshot, State } from "./client.ts";

export const uuid = "io.github.gimbuhh.millivolt";
export type GraphRange = { bottom: number; top: number };
export type Ranges = Record<string, GraphRange>;
export type Settings = {
    profileMode?: "fixed" | "current" | "cycle";
    cycleSlots?: string[];
    history?: string;
    ranges?: Ranges;
    gaugeTitle?: "top" | "bottom";
    display?: "graph" | "backdrop" | "gauge";
    color?: string;
    valuePosition?: "top" | "middle" | "bottom";
    profile?: string;
    mode?: string;
    skip?: string;
    sensor?: string;
    position?: "top" | "middle" | "bottom";
};
export const sensorColors = [
    ["auto", "Auto", ""],
    ["blue", "Blue", "#38BDF8"],
    ["purple", "Purple", "#A78BFA"],
    ["green", "Green", "#34D399"],
    ["amber", "Amber", "#FFB643"],
    ["coral", "Coral", "#FF737B"],
    ["white", "White", "#E2E8F0"],
] as const;

export function resolveSensorColor(sensorId: string, color?: string): string {
    const picked = sensorColors.find(([id, , hex]) => id === color && hex);
    if (picked) return picked[2];
    return sensorId.startsWith("frames.") ? "#FFB643"
        : sensorId.startsWith("cpu.") ? "#A78BFA"
        : "#38BDF8";
}
export const visibilityModes = [
    ["off", "Off"], ["in_games_only", "In games"], ["always_on", "Always on"],
] as const;

export const sensors = [
    ["gpu.temp_c", "GPU temp", "°C"], ["gpu.usage_pct", "GPU load", "%"],
    ["gpu.power_w", "GPU power", "W"], ["gpu.clock_mhz", "GPU clock", "MHz"],
    ["gpu.fan_pct", "GPU fan", "%"], ["gpu.fan_rpm", "Fan RPM", "RPM"],
    ["gpu.vram_used_mb", "VRAM", "MB"], ["cpu.temp_c", "CPU temp", "°C"],
    ["cpu.usage_pct", "CPU load", "%"], ["cpu.package_w", "CPU power", "W"],
    ["cpu.clock_mhz", "CPU clock", "MHz"], ["frames.fps", "FPS", ""],
    ["frames.one_pct_low_fps", "1% low", "FPS"], ["frames.frametime_ms", "Frame", "ms"],
];

export function validRange(range?: GraphRange): range is GraphRange {
    return !!range && Number.isFinite(range.bottom) && Number.isFinite(range.top)
        && range.bottom < range.top && Number.isFinite(range.top - range.bottom);
}

export type Sample = { at: number; value: number };

const MAX_SAMPLES = 300;

export function recordSample(samples: Sample[], at?: number, value?: number) {
    if (at === undefined || !Number.isFinite(at) || value === undefined) {
        samples.length = 0;
        return;
    }
    const last = samples.at(-1);
    if (last && last.at > at) samples.length = 0;
    if (last?.at === at) samples.pop();
    const cutoff = at - 60000;
    let drop = 0;
    while (drop < samples.length && samples[drop].at < cutoff) drop++;
    if (samples.length - drop >= MAX_SAMPLES) drop = samples.length - MAX_SAMPLES + 1;
    if (drop > 0) samples.splice(0, drop);
    samples.push({ at, value });
}

export function historyMs(history?: string) {
    return history === "15" ? 15000 : history === "60" ? 60000 : 30000;
}

const defaultGaugeTop: Record<string, number> = {
    "gpu.temp_c": 100, "gpu.usage_pct": 100, "gpu.power_w": 450, "gpu.clock_mhz": 3200,
    "gpu.fan_pct": 100, "gpu.fan_rpm": 3500, "gpu.vram_used_mb": 16384,
    "cpu.temp_c": 100, "cpu.usage_pct": 100, "cpu.package_w": 180, "cpu.clock_mhz": 6000,
    "frames.fps": 240, "frames.one_pct_low_fps": 240, "frames.frametime_ms": 33.3,
};

export function gaugeRange(id?: string, snapshot?: Snapshot, custom?: GraphRange): GraphRange {
    if (validRange(custom)) return custom;
    const [key] = sensorAt(id);
    if (key === "gpu.vram_used_mb") {
        const gpu = snapshot?.gpu;
        const total = typeof gpu === "object" ? gpu?.vram_total_mb : undefined;
        if (typeof total === "number" && Number.isFinite(total) && total > 0) return { bottom: 0, top: total };
    }
    return { bottom: 0, top: defaultGaugeTop[key] ?? 100 };
}

export function sensorAt(id?: string, ticks = 0) {
    const index = Math.max(0, sensors.findIndex(([key]) => key === id));
    return sensors[((index + ticks) % sensors.length + sensors.length) % sensors.length];
}

export function reading(id?: string, snapshot?: Snapshot) {
    const [key, title, unit] = sensorAt(id);
    const [section, field] = key.split(".");
    const source = snapshot?.[section];
    const n = typeof source === "object" ? source?.[field] : undefined;
    if (typeof n !== "number" || !Number.isFinite(n)) return { title, value: "n/a" };
    const number = n.toFixed(unit === "ms" ? 1 : 0);
    return { title, number, unit, sample: n, value: number + unit, percent: unit === "%" ? n : undefined };
}

export function options(state: Pick<State, "favorites"> | undefined, groups: Group[]) {
    const favorites = [0, 1, 2].map(slot => {
        const name = state?.favorites.find(f => f.slot === slot)?.label;
        return { value: "fav:" + slot, label: `Favorite ${slot + 1} · ${name ?? "Unassigned"}` };
    });
    return [...favorites, { value: "fav:0-or-stock", label: "Favorite 1 or Stock" }, { value: "stock", label: "Stock" },
        ...groups.map(group => ({ label: group.label,
            children: group.profiles.map(p => ({ label: p.label, value: "id:" + p.profile_id })) }))];
}

export function profileTarget(state: State, groups: Group[], choice = "fav:0-or-stock") {
    if (choice === "fav:0-or-stock") choice = state.favorites.some(f => f.slot === 0) ? "fav:0" : "stock";
    if (choice === "stock") return { label: "Stock", active: state.profile_known === true && state.active_profile === null, command: { action: "reset_to_stock" } as const };
    const profile = choice.startsWith("fav:")
        ? state.favorites.find(f => "fav:" + f.slot === choice)
        : groups.flatMap(g => g.profiles).find(p => "id:" + p.profile_id === choice);
    if (!profile) return { label: "Set profile" };
    return { label: profile.label, active: profile.profile_id === state.active_profile,
        command: { action: "apply_profile", profile_id: profile.profile_id } as const };
}

export const cycleSlots = ["fav:0", "fav:1", "fav:2", "stock"];

export function cycleTargets(favorites: State["favorites"], groups: Group[], selected = cycleSlots) {
    const targets = new Set<string | null>();
    for (const slot of cycleSlots) {
        if (!selected.includes(slot)) continue;
        if (slot === "stock") targets.add(null);
        else {
            const favorite = favorites.find(f => "fav:" + f.slot === slot);
            if (favorite) targets.add(favorite.profile_id);
        }
    }
    // Resolve only the IDs currently offered by Millivolt, in the same order as the inspector.
    for (const group of groups) {
        for (const profile of group.profiles) {
            if (selected.includes("id:" + profile.profile_id)) targets.add(profile.profile_id);
        }
    }
    return [...targets];
}

function nextProfile(settings: Settings, state: State, groups: Group[]): Command | undefined {
    if (!state.profile_known || state.capture_active || state.stress_active) return;
    const ids = cycleTargets(state.favorites, groups, settings.cycleSlots);
    if (ids.length < 2) return;
    const id = ids[(ids.indexOf(state.active_profile) + 1) % ids.length];
    return id === null ? { action: "reset_to_stock" } : { action: "apply_profile", profile_id: id };
}

export function pausedByTuningOnly(kind: string, settings: Settings, state?: State) {
    return !!state?.tuning_only && (kind === "overlay" || kind === "capture" ||
        (kind === "sensor" && sensorAt(settings.sensor)[0].startsWith("frames.")));
}

export function command(kind: string, settings: Settings, state: State, groups: Group[]): Command | undefined {
    if (pausedByTuningOnly(kind, settings, state) && !(kind === "overlay" && settings.mode === "cycle")) return;
    switch (kind) {
        case "profile":
            if (settings.profileMode === "current") return;
            if (settings.profileMode === "cycle") return nextProfile(settings, state, groups);
            return profileTarget(state, groups, settings.profile).command;
        case "overlay": {
            if (settings.mode === "cycle") return { action: "cycle_overlay_preset" };
            const skip = visibilityModes.find(([mode]) => mode === settings.skip)?.[0];
            return skip ? { action: "cycle_overlay_mode", skip } : { action: "cycle_overlay_mode" };
        }
        case "capture": return { action: "toggle_benchmark_capture" };
    }
}
