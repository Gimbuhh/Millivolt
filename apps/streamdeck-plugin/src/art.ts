import { gaugeRange, historyMs, pausedByTuningOnly, sensorAt, profileTarget, reading, resolveSensorColor, validRange, type Sample, type GraphRange, type Settings } from "./model.ts";
import type { Group, Snapshot, State } from "./client.ts";

const cyan = "#38BDF8", mint = "#34D399", amber = "#FFB643", white = "#F1F5F9", coral = "#FF737B";
type Position = NonNullable<Settings["position"]>;
export type Title = { position: Position; lines: number; fontSize: number };

const paths: Record<string, string> = {
    favorite: '<path d="M50 6 63 35 95 39 71 61 77 93 50 77 23 93 29 61 5 39 37 35Z"/>',
    profile: '<path d="M12 30h25m20 0h31M12 70h38m20 0h18"/><circle cx="47" cy="30" r="10"/><circle cx="60" cy="70" r="10"/>',
    power: '<path fill="currentColor" fill-opacity=".18" d="M21 77C7 31 51 24 83 11c5 46-12 82-55 70"/><path d="M12 91 62 41m-20 21 22-1"/>',
    deep: Array.from({ length: 6 }, (_, i) => `<path transform="rotate(${i * 60} 50 50)" d="M50 50V8M36 17l14 13 14-13"/>`).join(""),
    perf: '<path fill="currentColor" d="M59 8 15 57h31l-6 35 45-51H53z"/>',
    stock: '<circle cx="50" cy="50" r="39"/><circle cx="50" cy="50" r="12"/>',
    overlay: '<rect x="7" y="13" width="86" height="66" rx="9"/><path d="M22 48h14l9-18 12 33 8-15h13M35 92h30"/>',
    cycle: '<path d="m50 9 42 21-42 21L8 30zM9 49l41 21 41-21M9 69l41 21 41-21"/>',
    frames: '<path d="M5 63h15l15-38 18 50 12-28h28"/>',
    sensor: '<path d="M7 78h86M7 54l21-9 12 13 20-37 14 17 18-12"/>',
    capture: '<circle cx="50" cy="50" r="39"/><circle stroke="none" fill="currentColor" cx="50" cy="50" r="22"/>',
    recording: '<circle cx="50" cy="50" r="39"/><rect x="33" y="33" width="34" height="34" fill="currentColor" rx="4"/>',
};

export function glyph(kind: string, color = cyan) {
    return `<g fill="none" stroke="${color}" color="${color}" stroke-width="8" stroke-linejoin="round" stroke-linecap="round">${paths[kind].replaceAll("currentColor", color)}</g>`;
}

// Approximate Segoe UI Bold advances in em. Narrow letters should not cost as much as W.
function width(text: string) {
    return Array.from(text).reduce((sum, c) => sum + (/[ ilI.,:!'|]/.test(c) ? .3
        : /[wmMW@%]/.test(c) ? .95 : /[A-Z]/.test(c) ? .73 : c.charCodeAt(0) > 1024 ? 1 : .6), 0);
}

function line(raw: string, y: number, size: number, color: string, available = 130) {
    let text = raw.replace(/[\x00-\x1f]/g, " ").trim();
    if (width(text) * 15 > available) {
        const chars = Array.from(text);
        text = "";
        for (const c of chars) {
            if (width(text + c + "…") * 15 > available) break;
            text += c;
        }
        text += "…";
    }
    const px = Math.min(size, available / Math.max(1, width(text)));
    const safe = text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
    return `<text x="72" y="${y + px * .34}" text-anchor="middle" font-family="Segoe UI" font-weight="700" font-size="${px}" fill="${color}">${safe}</text>`;
}

function wrap(label: string) {
    if (width(label) <= 6.5) return [label];
    const words = label.split(/\s+/);
    let best = [label], score = Infinity;
    for (let i = 1; i < words.length; i++) {
        const pair = [words.slice(0, i).join(" "), words.slice(i).join(" ")];
        const max = Math.max(...pair.map(width));
        if (max < score) { best = pair; score = max; }
    }
    if (words.length === 1 && width(label) > 8.6) {
        const chars = Array.from(label), mid = Math.ceil(chars.length / 2);
        return [chars.slice(0, mid).join(""), chars.slice(mid).join("")];
    }
    return best;
}

function icon(name: string, color: string, center: number, size: number) {
    return `<g transform="translate(${72 - size / 2} ${center - size / 2}) scale(${size / 100})">${glyph(name, color)}</g>`;
}

// Stream Deck paints the user's title last. Leave its band clear, including for multiline titles.
function room(title: Title) {
    const height = Math.min(144, Math.max(38, title.fontSize * 2.6 * title.lines + 10));
    const space = (144 - height) / (title.position === "middle" ? 2 : 1);
    return { center: title.position === "top" ? 144 - space / 2 : space / 2, space };
}

// Slightly condense wide profile names before reducing their height.
function profileLine(text: string, y: number, size: number, color: string) {
    const scale = Math.max(.85, Math.min(1, 136 / (width(text) * size)));
    const label = line(text, y, size, color, 136 / scale);
    return scale === 1 ? label : `<g transform="translate(72 0) scale(${scale} 1) translate(-72 0)">${label}</g>`;
}

function button(name: string, label: string, color: string, position: Position, title?: Title, profile = false) {
    if (title) {
        const { center, space } = room(title);
        return icon(name, color, center, Math.min(98, space * .9));
    }
    const split = label.indexOf(" · ");
    const labels = split > 0 ? [label.slice(0, split), label.slice(split + 3)] : wrap(label);
    const two = labels.length === 2;
    const top = position === "top";
    if (position === "middle") {
        // Put the name in the center, with the category mark behind it.
        const mark = `<g opacity=".14">${icon(name, color, 72, 128)}</g>`;
        return mark + (two
            ? profileLine(labels[0], 53, 32, color) + profileLine(labels[1], 91, 36, white)
            : profileLine(label, 72, 40, white));
    }
    const y = top ? (two ? 31 : 21) : (two ? 110 : 122);
    const size = profile ? (two ? 70 : 88) : (two ? 78 : 94);
    const symbolY = top ? 144 - size / 2 - 5 : size / 2 + 5;
    let art = icon(name, color, symbolY, size);
    if (profile) {
        const center = top ? 35 : 109;
        return art + (two
            ? profileLine(labels[0], center - 15, 27, color) + profileLine(labels[1], center + 15, 30, white)
            : profileLine(label, y, 32, white));
    }
    if (two) art += line(labels[0], y - 13, 22, color) + line(labels[1], y + 13, 24, white);
    else art += line(label, y, 27, white);
    return art;
}

function trendPoints(history: Sample[], duration: number, percent: boolean, range: GraphRange | undefined, baseline: number, height: number, widthPx = 137) {
    const end = history.at(-1)?.at;
    if (end === undefined) return undefined;
    const samples = history.filter(s => end - s.at <= duration);
    if (samples.length < 2) return undefined;
    let lo = Infinity, hi = -Infinity;
    for (const s of samples) {
        if (s.value < lo) lo = s.value;
        if (s.value > hi) hi = s.value;
    }
    const mid = percent ? 50 : (lo + hi) / 2;
    const span = percent ? 100 : Math.max(hi - lo, Math.abs(mid) * .08, 2);
    const { bottom, top } = validRange(range) ? range : { bottom: mid - span / 2, top: mid + span / 2 };
    const points = samples.map(({ at, value: n }) => [widthPx - (end - at) * widthPx / duration,
        baseline - height * Math.max(0, Math.min(1, (n - bottom) / (top - bottom)))]);
    const d = points.map(([x, y], i) => (i ? "L" : "M") + x.toFixed(1) + " " + y.toFixed(1)).join("");
    return { points, d };
}

function trend(history: Sample[], duration: number, color: string, percent: boolean, range: GraphRange | undefined, baseline: number, height: number) {
    const curve = trendPoints(history, duration, percent, range, baseline, height);
    if (!curve) return "";
    const { points, d } = curve;
    return `<defs><linearGradient id="fade" x2="0" y2="1"><stop stop-color="${color}" stop-opacity=".62"/><stop offset="1" stop-color="${color}" stop-opacity="0"/></linearGradient></defs>
        <path d="${d}V${baseline + 8}H${Number(points[0][0].toFixed(1))}Z" fill="url(#fade)"/>
        <path d="${d}" stroke="${color}" stroke-width="3.5" stroke-linejoin="round" fill="none"/>
        <circle cx="137" cy="${Number(points.at(-1)![1].toFixed(1))}" r="4.5" fill="${color}"/>`;
}

// Soft full-key backdrop graph: layered translucent halo strokes mimic a blurred background
// trace using pure SVG Tiny primitives (Qt QSvgRenderer ignores <filter>/<feGaussianBlur>).
function backdropTrend(history: Sample[], duration: number, color: string, percent: boolean, range: GraphRange | undefined) {
    const curve = trendPoints(history, duration, percent, range, 138, 128, 144);
    if (!curve) return "";
    const { points, d } = curve;
    return `<defs><linearGradient id="fade" x2="0" y2="1"><stop stop-color="${color}" stop-opacity=".22"/><stop offset="1" stop-color="${color}" stop-opacity=".02"/></linearGradient></defs>
        <path d="${d}V144H${Number(points[0][0].toFixed(1))}Z" fill="url(#fade)"/>
        <path d="${d}" stroke="${color}" stroke-width="20" stroke-opacity=".06" stroke-linejoin="round" stroke-linecap="round" fill="none"/>
        <path d="${d}" stroke="${color}" stroke-width="11" stroke-opacity=".12" stroke-linejoin="round" stroke-linecap="round" fill="none"/>
        <path d="${d}" stroke="${color}" stroke-width="4" stroke-opacity=".24" stroke-linejoin="round" stroke-linecap="round" fill="none"/>`;
}

// Middle and Full graph put text over the graph: a dark outline drawn first keeps it readable
// where the line passes behind it (SVG Tiny has no paint-order, so the outline is a separate text).
function outlined(text: string, strokeWidth = 7) {
    return text.replace(" font-family=", ` stroke="#080C12" stroke-width="${strokeWidth}" stroke-linejoin="round" font-family=`) + text;
}

// Use the widest sensor label as the reference so adjacent keys share a type scale.
const sensorLabelSize = 138 / width("GPU power");
const sensorValueSize = 39;
const centeredSensorValueSize = 46;
const gaugeLabelSize = Math.min(21, 130 / width("GPU power"));

function polar(cx: number, cy: number, r: number, deg: number): [number, number] {
    const rad = deg * Math.PI / 180;
    return [cx + r * Math.cos(rad), cy + r * Math.sin(rad)];
}

function arc(cx: number, cy: number, r: number, startDeg: number, endDeg: number) {
    const [x1, y1] = polar(cx, cy, r, startDeg);
    const [x2, y2] = polar(cx, cy, r, endDeg);
    const span = ((endDeg - startDeg) % 360 + 360) % 360;
    return `M${x1.toFixed(1)} ${y1.toFixed(1)}A${r} ${r} 0 ${span > 180 ? 1 : 0} 1 ${x2.toFixed(1)} ${y2.toFixed(1)}`;
}

// Precision 240° upright arc gauge. Changing title position moves the dial vertically
// without flipping the sweep; missing readings draw only the empty track and "n/a".
function gauge(
    label: string,
    value: string,
    number: string | undefined,
    unit: string | undefined,
    sample: number | undefined,
    color: string,
    range: GraphRange,
    position: Settings["gaugeTitle"],
    title?: Title,
) {
    const top = (title?.position ?? position) === "top";
    const band = title && room(title);
    if (band && band.space < 62) {
        return line(value, band.center, Math.min(34, band.space), white);
    }
    const cx = 72;
    const r = band ? Math.min(58, Math.floor(band.space * .45)) : top ? 56 : 58;
    const cy = band ? band.center : top ? 98 : 68;
    const stroke = Number((r * .16).toFixed(1));
    const start = 150, sweep = 240;
    const inner = r * 1.56;
    let art = `<path d="${arc(cx, cy, r, start, start + sweep)}" fill="none" stroke="#1A2433" stroke-width="${stroke}" stroke-linecap="round"/>`;
    if (sample !== undefined && number !== undefined) {
        const fraction = Math.max(0, Math.min(1, (sample - range.bottom) / (range.top - range.bottom)));
        const end = start + sweep * Math.max(0.002, fraction);
        const [tx, ty] = polar(cx, cy, r, end);
        art += `<path d="${arc(cx, cy, r, start, end)}" fill="none" stroke="${color}" stroke-width="${stroke}" stroke-linecap="round"/>`
            + `<circle cx="${Number(tx.toFixed(1))}" cy="${Number(ty.toFixed(1))}" r="${Number((stroke * .34).toFixed(1))}" fill="${white}"/>`;
    }
    const shortUnit = !!unit && (unit.length === 1 || unit === "\u00b0C");
    const stacked = sample !== undefined && number !== undefined && !!unit && !shortUnit;
    const valY = cy - (stacked ? 0 : 2);
    const baseVal = r * .74;
    if (sample !== undefined && number !== undefined && shortUnit) {
        const unitScale = .72;
        const unitEm = unit === "\u00b0C" ? 1.12 : width(unit);
        const unitsEm = width(number) + unitEm * unitScale;
        const sz = Math.min(baseVal, inner / Math.max(1, unitsEm));
        const unitSz = sz * unitScale;
        art += `<text x="72" y="${Number((valY + sz * .35).toFixed(1))}" text-anchor="middle" font-family="Segoe UI" font-weight="700" font-size="${Number(sz.toFixed(1))}" fill="${white}">${number}<tspan font-size="${Number(unitSz.toFixed(1))}" fill="#DCE4EE">${unit}</tspan></text>`;
    } else if (stacked) {
        art += line(number, valY - r * .17, r * .63, white, inner)
            + line(unit, valY + r * .34, r * .33, "#DCE4EE", inner);
    } else {
        art += line(value, valY, baseVal, sample === undefined ? "#94A3B8" : white, inner);
    }
    if (!title) {
        art += line(label, top ? 19 : 124, gaugeLabelSize, color, 130);
    }
    return art;
}

function sensor(settings: Settings, snapshot: Snapshot | undefined, samples: Sample[], title?: Title) {
    const { title: label, value, number, unit, sample, percent } = reading(settings.sensor, snapshot);
    const id = settings.sensor ?? "gpu.temp_c";
    const color = resolveSensorColor(id, settings.color);
    if (settings.display === "gauge") {
        return gauge(label, value, number, unit, sample, color, gaugeRange(id, snapshot, settings.ranges?.[id]), settings.gaugeTitle, title);
    }
    const compact = !!unit && unit.length > 1 && unit !== "°C";
    if (settings.display === "backdrop") {
        const graph = number ? backdropTrend(samples, historyMs(settings.history), color, percent !== undefined, settings.ranges?.[id]) : "";
        const metricText = compact && number ? number + " " + unit : value;
        const metricColor = sample === undefined ? "#94A3B8" : white;
        if (!title) {
            const name = line(label, 21, sensorLabelSize, color, 134);
            const metric = line(metricText, 72, centeredSensorValueSize, metricColor, 136);
            return graph + outlined(name, 4) + outlined(metric, 6);
        }
        const { center, space } = room(title);
        if (space < 22) return graph;
        const metric = line(metricText, center, Math.min(centeredSensorValueSize, space * .82), metricColor, 136);
        return graph + outlined(metric, 7);
    }
    if (!title) {
        const centered = settings.valuePosition === "middle";
        const flipped = settings.valuePosition === "top";
        const name = line(label, flipped ? 122 : 21, sensorLabelSize, color, 138);
        const metric = line(compact && number ? number + " " + unit : value,
            centered ? 72 : flipped ? 24 : 119, centered ? centeredSensorValueSize : sensorValueSize, white, 136);
        // Middle: the graph fills the key from under the name to the bottom, behind the value.
        const graph = number ? trend(samples, historyMs(settings.history), color, percent !== undefined, settings.ranges?.[id],
            centered ? 136 : 99, centered ? 98 : 54) : "";
        return graph + name + (centered ? outlined(metric) : metric);
    }
    const { center, space } = room(title);
    const middle = title?.position === "middle";
    let art = "";
    if (space >= 22) {
        const y = !middle && space >= 90 ? center - 18 : center;
        if (compact && number && space >= 90) {
            art += line(number, y - 7, sensorValueSize, white) + line(unit, y + 21, 17, color);
        } else {
            art += line(value, y, Math.min(sensorValueSize, space * .82), white);
        }
    }
    if (value !== "n/a") {
        const shift = title?.position === "bottom" ? space - 144 : 0;
        if (space >= 90 || (middle && space >= 46))
            art += `<g transform="translate(0 ${shift})">${trend(samples, historyMs(settings.history), color, percent !== undefined, settings.ranges?.[id], 136, 32)}</g>`;
    }
    return art;
}

function switching(frame: number, title?: Title) {
    const { center, space } = title ? room(title) : { center: 54, space: 96 };
    const radius = Math.min(34, space * .36);
    return `<g transform="translate(72 ${center}) rotate(${frame * 30})" fill="none" stroke-width="8">
        <circle r="${radius}" stroke="#233546"/>
        <circle r="${radius}" stroke="${cyan}" stroke-linecap="round" stroke-dasharray="${radius * 2.4} ${radius * 4}"/>
    </g>` + (title ? "" : line("Switching", 118, 26, white, 136));
}

function pausedKey(kind: string, settings: Settings, state: State, title?: Title) {
    const cycle = kind === "overlay" && settings.mode === "cycle";
    const name = kind === "sensor" ? "frames" : cycle ? "cycle" : kind;
    const label = kind === "sensor" ? sensorAt(settings.sensor)[1] : cycle ? state.active_overlay_preset_name
        : kind === "overlay" ? "Overlay" : "Capture";
    const { center, space } = title ? room(title) : { center: 74, space: 76 };
    const scale = Math.min(1, space / 76);
    const art = `<g transform="translate(72 ${center}) scale(${scale}) translate(-72 -74)">`
        + icon(name, "#8097B0", 73, 68)
        + '<circle cx="98" cy="92" r="22" fill="#AACFF6" stroke="#080C12" stroke-width="5"/>'
        + '<path stroke="#142337" stroke-width="6" d="M92 84v16m12-16v16"/></g>';
    return title ? art : line(label, 22, 24, white) + art + line("Tuning only", 125, 21, "#A6CEF4");
}

export function key(kind: string, settings: Settings, state?: State, groups: Group[] = [], snapshot?: Snapshot,
    title?: Title, samples: Sample[] = [], switchingFrame?: number) {
    let content = "";
    if (!state) {
        const y = title ? room(title).center : 72;
        content = line("Millivolt", y - 14, 22, white) + line("Offline", y + 14, 24, coral);
    } else if (pausedByTuningOnly(kind, settings, state)) {
        content = pausedKey(kind, settings, state, title);
    } else if (kind === "profile" && switchingFrame !== undefined) {
        content = switching(switchingFrame, title);
    } else if (kind === "sensor") {
        content = sensor(settings, snapshot, samples, title);
    } else if (kind === "profile") {
        const live = settings.profileMode === "current" || settings.profileMode === "cycle";
        if (live && !state.profile_known) {
            content = button("profile", "Unknown", "#94A3B8", settings.position ?? "bottom", title, true);
        } else {
            const choice = live ? (state.active_profile ? "id:" + state.active_profile : "stock") : settings.profile;
            const target = profileTarget(state, groups, choice);
            const id = live ? state.active_profile ?? "" :
                target.command?.action === "apply_profile" ? target.command.profile_id : "";
            const label = live && id && !target.command ? state.active_profile_label || id : target.label;
            const name = !target.command && choice?.startsWith("fav:") ? "favorite"
                : target.command?.action === "reset_to_stock" ? "stock" : /-(power|deep|perf)-[1-4]-/.exec(id)?.[1] ?? "profile";
            const color = ({ power: mint, deep: cyan, perf: amber, favorite: amber, stock: "#B7C7DA" } as Record<string, string>)[name] ?? "#B6A1FF";
            content = button(name, label, color, settings.position ?? "bottom", title, true);
            if (!live && target.active && state.profile_known !== false) {
                const bottom = (title?.position ?? settings.position) === "top";
                content += `<circle cx="124" cy="${bottom ? 124 : 20}" r="6" fill="#34D399"/>`;
            }
        }
    } else if (kind === "overlay") {
        const cycle = settings.mode === "cycle";
        const label = cycle ? state.active_overlay_preset_name
            : (({ off: "Off", always_on: "Always on", in_games_only: "In games" } as Record<string, string | undefined>)[state.overlay_visibility_mode] ?? "Overlay");
        content = button(cycle ? "cycle" : "overlay", label, !cycle && state.overlay_visibility_mode === "off" ? "#94A3B8" : cyan, "bottom", title);
    } else {
        const rec = state.capture?.recording;
        const label = rec ? `REC ${state.capture!.elapsed_s}s` : state.capture ? "Ready"
            : state.stress_active ? "Stress" : state.capture_active ? "Busy"
            : state.capture_result === "saved" ? "Saved" : state.capture_result === "failed" ? "Not saved"
            : state.capture_result === "cancelled" ? "Cancelled" : "Capture";
        content = button(rec ? "recording" : "capture", label, rec ? coral : amber, "bottom", title);
    }
    return `<svg xmlns="http://www.w3.org/2000/svg" width="288" height="288" viewBox="0 0 144 144"><rect width="144" height="144" fill="#080C12"/>${content}</svg>`;
}
