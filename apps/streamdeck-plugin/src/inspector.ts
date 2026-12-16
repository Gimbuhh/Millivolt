import type { Group, State } from "./client.ts";
import { cycleSlots, cycleTargets, options, sensorColors, sensors, sensorAt, validRange, visibilityModes, type Ranges } from "./model.ts";

type Choice = { label: string; value: string; swatch?: string };
type Row = Choice | { label: string; children: Choice[] };

declare const SDPIComponents: {
    useSettings<T = string>(key: string, changed: (value?: T) => void, delay: number):
        [() => Promise<T | undefined>, (value: T) => Promise<void>];
    streamDeckClient: {
        send(type: "sendToPlugin", payload: { event: "profiles" }): Promise<void>;
        sendToPropertyInspector: {
            subscribe(listener: (ev: { payload: { event: string; groups: Group[]; favorites?: State["favorites"] } }) => void): void;
        };
    };
};

function renderRows(list: HTMLElement, rows: Row[], add: (item: Choice) => void) {
    list.replaceChildren();
    for (const row of rows) {
        if ("children" in row) {
            const heading = document.createElement("strong");
            heading.textContent = row.label;
            list.append(heading);
            row.children.forEach(add);
        } else add(row);
    }
}

// Keep the entire interaction in the inspector document, including keyboard navigation.
// A selection only saves a setting. Only the plugin's keyDown handler can apply a profile.
function choices(name: string, fallback: string, rows: Row[], changed?: (selection: string) => void) {
    const list = document.getElementById(name)!;
    let selected = fallback;
    let rendered = "";
    function sync(value = fallback) {
        selected = value;
        changed?.(selected);
        for (const input of list.querySelectorAll("input")) {
            input.checked = input.value === selected;
            if (input.checked) input.scrollIntoView({ block: "nearest" });
        }
    }
    const [get, set] = SDPIComponents.useSettings(name, sync, 0);
    function add(item: Choice) {
        const label = document.createElement("label");
        const input = document.createElement("input");
        input.type = "radio";
        input.name = name;
        input.value = item.value;
        input.addEventListener("change", () => {
            if (input.checked) {
                selected = input.value;
                changed?.(selected);
                void set(selected);
            }
        });
        if (item.swatch !== undefined) {
            const dot = document.createElement("span");
            dot.className = item.swatch ? "swatch" : "swatch swatch-auto";
            if (item.swatch) dot.style.background = item.swatch;
            label.append(input, dot, item.label);
        } else {
            label.append(input, item.label);
        }
        list.append(label);
    }
    function render(items: Row[]) {
        const next = JSON.stringify(items);
        if (next === rendered) return;
        rendered = next;
        renderRows(list, items, add);
        sync(selected);
    }
    render(rows);
    void get().then(sync);
    return render;
}

function graphLimits() {
    const bottom = document.querySelector<HTMLInputElement>("#bottom")!;
    const top = document.querySelector<HTMLInputElement>("#top")!;
    const error = document.getElementById("error")!;
    let ranges: Ranges = {};
    let sensor = sensors[0][0];
    let display = "graph";
    function updateCaption() {
        const [, , unit] = sensorAt(sensor);
        const kind = display === "gauge" ? "Gauge" : "Graph";
        document.getElementById("scale")!.textContent = kind + " (" + (unit || "FPS") + ")";
    }
    function show(saved = ranges) {
        ranges = saved;
        const range = ranges[sensor];
        bottom.value = validRange(range) ? String(range.bottom) : "";
        top.value = validRange(range) ? String(range.top) : "";
        error.hidden = true;
    }
    const [get, set] = SDPIComponents.useSettings<Ranges>("ranges", saved => show(saved ?? {}), 0);
    void get().then(saved => show(saved ?? {}));
    function decimal(input: HTMLInputElement) {
        const value = input.value.trim().replace(",", ".");
        return /^[+-]?(?:\d+\.?\d*|\.\d+)$/.test(value) ? Number(value) : NaN;
    }
    function save() {
        const next = { ...ranges };
        if (!bottom.value.trim() && !top.value.trim()) {
            if (!(sensor in ranges)) { error.hidden = true; return; }
            delete next[sensor];
        } else {
            const range = { bottom: decimal(bottom), top: decimal(top) };
            if (!validRange(range)) {
                error.textContent = "Enter both limits with Top above Bottom, or choose Auto.";
                error.hidden = false;
                return;
            }
            next[sensor] = range;
        }
        show(next);
        void set(next);
    }
    for (const input of [bottom, top]) {
        input.addEventListener("input", () => { error.hidden = true; });
        input.addEventListener("change", () => {
            if (bottom.value.trim() && top.value.trim()) save();
        });
        input.addEventListener("blur", event => {
            // Moving to the other field is part of the same edit.
            if (event.relatedTarget !== bottom && event.relatedTarget !== top
                && (!bottom.value.trim() || !top.value.trim())) save();
        });
        input.addEventListener("keydown", event => {
            if (event.key === "Enter") save();
            if (event.key === "Escape") show();
        });
    }
    document.getElementById("auto")!.addEventListener("click", () => {
        bottom.value = top.value = "";
        save();
    });
    return {
        setSensor(id: string) {
            const [key] = sensorAt(id);
            sensor = key;
            updateCaption();
            show();
        },
        setDisplay(mode: string) {
            display = mode;
            updateCaption();
        },
    };
}

function profileCycleChoices() {
    const list = document.getElementById("cycleSlots")!;
    let favorites: State["favorites"] = [];
    let selected = cycleSlots;
    let groups: Group[] = [];
    let rendered = "";
    function sync(slots = cycleSlots) {
        selected = slots;
        for (const input of list.querySelectorAll("input")) {
            input.checked = slots.includes(input.value);
        }
        const count = cycleTargets(favorites, groups, slots).length;
        document.getElementById("cycle-hint")!.textContent = count < 2
            ? "Choose at least two different profiles. Empty favorites and duplicates are skipped."
            : count + " profiles. Press to advance in list order.";
    }
    const [get, set] = SDPIComponents.useSettings<string[]>("cycleSlots", sync, 0);
    function add(item: Choice) {
        const label = document.createElement("label");
        const input = document.createElement("input");
        input.type = "checkbox";
        input.value = item.value;
        input.addEventListener("change", () => {
            const slots = input.checked
                ? (selected.includes(item.value) ? selected : [...selected, item.value])
                : selected.filter(slot => slot !== item.value);
            sync(slots);
            void set(slots);
        });
        if (item.swatch !== undefined) {
            const dot = document.createElement("span");
            dot.className = item.swatch ? "swatch" : "swatch swatch-auto";
            if (item.swatch) dot.style.background = item.swatch;
            label.append(input, dot, item.label);
        } else {
            label.append(input, item.label);
        }
        list.append(label);
    }
    function update(rows: Row[], available: Group[], assigned: State["favorites"] = []) {
        groups = available;
        favorites = assigned;
        const next = JSON.stringify(rows);
        if (next !== rendered) {
            rendered = next;
            renderRows(list, rows, item => {
                if (item.value !== "fav:0-or-stock") add(item);
            });
        }
        sync(selected);
    }
    void get().then(sync);
    return update;
}

function visibilityChoices() {
    const list = document.getElementById("visibility")!;
    function sync(skip = "") {
        const limited = visibilityModes.some(([mode]) => mode === skip);
        for (const input of list.querySelectorAll("input")) {
            input.checked = input.value !== skip;
            input.disabled = limited && input.checked;
        }
    }
    const [get, set] = SDPIComponents.useSettings("skip", sync, 0);
    for (const [mode, title] of visibilityModes) {
        const label = document.createElement("label");
        const input = document.createElement("input");
        input.type = "checkbox";
        input.value = mode;
        input.addEventListener("change", () => {
            const skip = input.checked ? "" : mode;
            sync(skip);
            void set(skip);
        });
        label.append(input, title);
        list.append(label);
    }
    sync();
    void get().then(sync);
}

switch (document.body.dataset.action) {
    case "profile": {
        const cycle = profileCycleChoices();
        choices("profileMode", "fixed", [
            { value: "fixed", label: "Fixed profile" },
            { value: "current", label: "Current profile" },
            { value: "cycle", label: "Cycle profiles" },
        ], mode => {
            document.getElementById("fixed-options")!.hidden = mode !== "fixed";
            document.getElementById("current-hint")!.hidden = mode !== "current";
            document.getElementById("cycle-options")!.hidden = mode !== "cycle";
        });
        const update = choices("profile", "fav:0-or-stock", []);
        choices("position", "bottom", ["Top", "Middle", "Bottom"].map(label => ({ label, value: label.toLowerCase() })));
        const client = SDPIComponents.streamDeckClient;
        client.sendToPropertyInspector.subscribe(({ payload }) => {
            if (payload.event === "profiles") {
                const rows = options({ favorites: payload.favorites ?? [] }, payload.groups);
                update(rows);
                cycle(rows, payload.groups, payload.favorites);
            }
        });
        const refresh = () => client.send("sendToPlugin", { event: "profiles" });
        document.getElementById("refresh")!.addEventListener("click", refresh);
        document.getElementById("refresh-cycle")!.addEventListener("click", refresh);
        void refresh();
        break;
    }
    case "sensor": {
        const limits = graphLimits();
        choices("display", "graph", [
            { value: "graph", label: "Graph" },
            { value: "backdrop", label: "Full graph" },
            { value: "gauge", label: "Gauge" },
        ], mode => {
            document.getElementById("value-position-options")!.hidden = mode !== "graph";
            document.getElementById("history-options")!.hidden = mode === "gauge";
            document.getElementById("gauge-options")!.hidden = mode !== "gauge";
            limits.setDisplay(mode);
        });
        choices("color", "auto", sensorColors.map(([value, label, swatch]) => ({ value, label, swatch })));
        choices("gaugeTitle", "bottom", [
            { value: "top", label: "Top" },
            { value: "bottom", label: "Bottom" },
        ]);
        choices("valuePosition", "bottom", [
            { value: "top", label: "Top" },
            { value: "middle", label: "Middle" },
            { value: "bottom", label: "Bottom" },
        ]);
        choices("history", "30", ["15", "30", "60"].map(value => ({ value, label: value + " s" })));
        choices("sensor", "gpu.temp_c", sensors.map(([value, label]) => ({ value, label })), id => limits.setSensor(id));
        break;
    }
    case "overlay":
        visibilityChoices();
        choices("mode", "toggle", [
            { value: "toggle", label: "Cycle visibility" },
            { value: "cycle", label: "Cycle presets" },
        ], mode => {
            document.getElementById("visibility-options")!.hidden = mode === "cycle";
        });
}
