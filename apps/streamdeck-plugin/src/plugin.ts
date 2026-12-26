import deck, { type Action } from "@elgato/streamdeck";
import { Client } from "./client.ts";
import { command, pausedByTuningOnly, reading, recordSample, sensorAt, type Sample, type Settings } from "./model.ts";
import { key, type Title } from "./art.ts";

const client = new Client();
type Control = { action: Action<Settings>; settings: Settings; last?: string; title?: Title; samples: Sample[]; sensor?: string };
const visible = new Map<string, Control>();
const kind = (action: Action<Settings>) => action.manifestId.split(".").at(-1)!;

// The server acknowledges the command before sending state_sync.
type Switch = { control: Control; target: string | null; accepted: boolean; frame: number; animation: NodeJS.Timeout };
let pending: Switch | undefined;

function finishSwitch(change: Switch, success: boolean) {
    if (pending !== change) return;
    clearInterval(change.animation);
    pending = undefined;
    const { control } = change;
    if (visible.get(control.action.id) !== control || !control.action.isKey()) return;
    draw(control);
    if (!client.state) return;
    if (success) void control.action.showOk();
    else void control.action.showAlert();
}

function checkSwitch(change: Switch) {
    if (!client.state?.profile_known) finishSwitch(change, false);
    else if (change.accepted && client.state.active_profile === change.target) finishSwitch(change, true);
}

function startSwitch(control: Control, target: string | null) {
    const started = performance.now();
    // setImage accepts still images. Only animate while the switch is outstanding.
    const change: Switch = {
        control, target, accepted: false, frame: 0,
        animation: setInterval(() => {
            if (performance.now() - started >= 30000) return finishSwitch(change, false);
            change.frame = (change.frame + 1) % 12;
            if (visible.get(control.action.id) === control) draw(control);
        }, 80),
    };
    pending = change;
    draw(control);
    return change;
}

function draw(control: Control) {
    const { action, settings } = control;
    if (action.isKey()) {
        if (control.sensor !== settings.sensor || !client.state || pausedByTuningOnly(kind(action), settings, client.state)) {
            control.samples.length = 0;
            control.sensor = settings.sensor;
        }
        const image = key(kind(action), settings, client.state, client.groups, client.snapshot,
            control.title, control.samples,
            pending?.control === control ? pending.frame : undefined);
        if (image === control.last) return;
        control.last = image;
        void action.setImage("data:image/svg+xml;base64," + Buffer.from(image).toString("base64"));
    } else if (action.isDial()) {
        const { title, value, percent } = pausedByTuningOnly("sensor", settings, client.state)
            ? { title: sensorAt(settings.sensor)[1], value: "Tuning only", percent: undefined }
            : client.state ? reading(settings.sensor, client.snapshot)
            : { title: "Millivolt", value: "Offline", percent: undefined };
        const feedback = { title, value, icon: "imgs/sensor.svg",
            indicator: percent === undefined ? { opacity: 0 as const } : { opacity: 1 as const, value: percent } };
        const next = JSON.stringify(feedback);
        if (next === control.last) return;
        control.last = next;
        void action.setFeedback(feedback);
    }
}

function showProfiles() {
    if (deck.ui.action?.manifestId.endsWith(".profile"))
        void deck.ui.sendToPropertyInspector({ event: "profiles", favorites: client.state?.favorites ?? [], groups: client.groups });
}

client.changed = event => {
    if (pending && (event === "state" || event === "offline")) checkSwitch(pending);
    for (const control of visible.values()) {
        if (event === "telemetry") {
            if (kind(control.action) !== "sensor") continue;
            if (control.action.isDial()) {
                draw(control);
                continue;
            }
            const { sample } = reading(control.settings.sensor, client.snapshot);
            recordSample(control.samples, client.snapshot?.timestamp_ms, sample);
        }
        draw(control);
    }
    if (event !== "telemetry") showProfiles();
};
deck.ui.onSendToPlugin<{ event?: string }>(ev => {
    if (ev.payload.event !== "profiles") return;
    showProfiles();
    client.send({ action: "list_profiles" });
});
deck.actions.onWillAppear<Settings>(({ action, payload }) => {
    const control: Control = { action, settings: payload.settings, samples: [] };
    visible.set(action.id, control);
    draw(control);
});
deck.actions.onTitleParametersDidChange(({ action, payload }) => {
    const control = visible.get(action.id);
    if (!control || !action.isKey()) return;
    const { showTitle, titleAlignment, fontSize } = payload.titleParameters;
    control.title = showTitle && payload.title.trim()
        ? { position: titleAlignment, lines: payload.title.split("\n").length, fontSize }
        : undefined;
    draw(control);
});
deck.actions.onWillDisappear(({ action }) => {
    if (pending?.control.action.id === action.id) {
        clearInterval(pending.animation);
        pending = undefined;
    }
    visible.delete(action.id);
});
deck.settings.onDidReceiveSettings<Settings>(({ action, payload }) => {
    const control = visible.get(action.id);
    if (control) {
        control.settings = payload.settings;
        draw(control);
    }
});

function rotate(action: Action<Settings>, ticks: number) {
    const control = visible.get(action.id);
    if (!control) return;
    const [sensor] = sensorAt(control.settings.sensor, ticks);
    control.settings = { ...control.settings, sensor };
    draw(control);
    void action.setSettings(control.settings);
}
deck.actions.onDialRotate(({ action, payload }) => rotate(action, payload.ticks));
deck.actions.onKeyDown<Settings>(({ action, payload }) => {
    const actionKind = kind(action);
    if (actionKind === "sensor") return rotate(action, 1);
    if (actionKind === "profile" && payload.settings.profileMode === "current") return;
    const request = client.state && command(actionKind, payload.settings, client.state, client.groups);
    if (!request && pausedByTuningOnly(actionKind, payload.settings, client.state)) return;
    if (!request) return void action.showAlert();
    const control = visible.get(action.id);
    if (pending && actionKind === "profile") {
        if (request.action !== "reset_to_stock" || pending.target === null) return;
        finishSwitch(pending, false);
    }
    if (control &&
        (request.action === "apply_profile" || request.action === "reset_to_stock")) {
        const change = startSwitch(control, request.action === "apply_profile" ? request.profile_id : null);
        client.send(request, ok => {
            if (!ok) return finishSwitch(change, false);
            change.accepted = true;
            checkSwitch(change);
        });
        return;
    }
    client.send(request, ok => {
        if (!ok) void action.showAlert();
        else if (actionKind === "profile") void action.showOk();
    });
});

await deck.connect();
await client.start();
