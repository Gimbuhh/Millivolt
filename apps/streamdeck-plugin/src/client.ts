import { readFile } from "node:fs/promises";
import { join } from "node:path";
import WebSocket from "ws";

export type Profile = { profile_id: string; label: string };
export type Group = { label: string; profiles: Profile[] };
export type State = {
    type: "state_sync";
    active_profile: string | null;
    active_profile_label?: string | null;
    profile_known?: boolean;
    favorites: (Profile & { slot: number })[];
    tuning_only?: boolean;
    overlay_visibility_mode: "always_on" | "in_games_only" | "off";
    active_overlay_preset_name: string;
    capture_result?: "saved" | "cancelled" | "failed" | null;
    capture_active: boolean;
    stress_active: boolean;
    capture: { recording: boolean; elapsed_s: number } | null;
    profiles_rev?: number;
};
export type Snapshot = { timestamp_ms?: number; [field: string]: Record<string, number | null> | number | null | undefined };
type Message = State | { type: "telemetry"; snapshot: Snapshot }
    | { type: "profile_list"; groups: Group[] }
    | { type: "ack"; ok: boolean } | { type: "error" };
export type Command = { action: "apply_profile"; profile_id: string }
    | { action: "cycle_overlay_mode"; skip?: State["overlay_visibility_mode"] }
    | { action: "reset_to_stock" | "cycle_overlay_preset"
        | "toggle_benchmark_capture" | "list_profiles" | "subscribe_telemetry" };

export function connectLocal(file: unknown) {
    if (!file || typeof file !== "object") throw Error("Missing API details");
    const { port, token, protocol_version } = file as Record<string, unknown>;
    // Version 2 added what the plugin uses; later versions only add to it.
    if (typeof protocol_version !== "number" || !Number.isInteger(protocol_version) || protocol_version < 2
        || typeof port !== "number" || !Number.isInteger(port)
        || port < 1 || port > 65535 || typeof token !== "string" || !/^[a-f0-9]{64}$/.test(token))
        throw Error("Invalid API details");

    return new WebSocket(`ws://127.0.0.1:${port}`, {
        headers: { Authorization: "Bearer " + token },
        followRedirects: false, handshakeTimeout: 3000, maxPayload: 65536,
    });
}

export const STALE_TELEMETRY_MS = 5_000;

export class Client {
    state?: State;
    snapshot?: Snapshot;
    groups: Group[] = [];
    staleMs = STALE_TELEMETRY_MS;
    private socket?: WebSocket;
    private delay = 500;
    private pending: ((ok: boolean) => void)[] = [];
    private retry?: NodeJS.Timeout;
    private staleTimer?: NodeJS.Timeout;
    private stopped = false;
    changed: (event: "state" | "telemetry" | "profiles" | "offline") => void = () => {};

    async start(path = process.env.LOCALAPPDATA && join(process.env.LOCALAPPDATA, "Millivolt", "api.json")) {
        if (!path) return;
        try {
            const file = JSON.parse(await readFile(path, "utf8"));
            if (this.stopped) return;
            const socket = this.socket = connectLocal(file);
            socket.on("error", () => socket.terminate());
            socket.on("close", () => this.disconnected(path));
            socket.on("message", data => {
                try { this.receive(JSON.parse(data.toString())); }
                catch { socket.terminate(); }
            });
        } catch { this.disconnected(path); }
    }

    stop() {
        this.stopped = true;
        clearTimeout(this.retry);
        clearTimeout(this.staleTimer);
        this.staleTimer = undefined;
        this.socket?.terminate();
    }

    private disconnected(path: string) {
        clearTimeout(this.staleTimer);
        this.staleTimer = undefined;
        this.socket = this.state = this.snapshot = undefined;
        this.groups = [];
        for (const done of this.pending.splice(0)) done(false);
        this.changed("offline");
        if (this.stopped) return;
        this.retry = setTimeout(() => this.start(path), this.delay);
        this.delay = Math.min(15000, this.delay * 2);
    }

    // One reply per request, in order. Never replay a key press after reconnect.
    send(command: Command, done: (ok: boolean) => void = () => {}) {
        if (!this.state || this.socket?.readyState !== WebSocket.OPEN || this.pending.length >= 32)
            return done(false);
        this.pending.push(done);
        try {
            this.socket.send(JSON.stringify(command));
        } catch {
            this.pending.pop();
            done(false);
        }
    }

    private receive(msg: Message) {
        switch (msg.type) {
            case "state_sync":
                if (!Array.isArray(msg.favorites)) throw Error("Invalid state");
                // Never replay the last game's FPS while waiting for fresh telemetry.
                if (msg.tuning_only && this.snapshot) this.snapshot.frames = null;
                if (!this.state) {
                    this.delay = 500;
                    this.state = msg;
                    this.send({ action: "subscribe_telemetry" });
                    this.send({ action: "list_profiles" });
                } else if (msg.profiles_rev !== this.state.profiles_rev) {
                    // The list changed (the card became known, a profile was saved or deleted).
                    this.state = msg;
                    this.send({ action: "list_profiles" });
                }
                this.state = msg;
                this.changed("state");
                break;
            case "telemetry":
                this.snapshot = msg.snapshot;
                if (this.state?.tuning_only) this.snapshot.frames = null;
                clearTimeout(this.staleTimer);
                this.staleTimer = setTimeout(() => {
                    this.staleTimer = undefined;
                    if (this.snapshot !== undefined) {
                        this.snapshot = undefined;
                        this.changed("telemetry");
                    }
                }, this.staleMs);
                this.changed("telemetry");
                break;
            case "profile_list":
                if (!Array.isArray(msg.groups)) throw Error("Invalid profile list");
                this.pending.shift()?.(true);
                this.groups = msg.groups;
                this.changed("profiles");
                break;
            case "ack":
            case "error":
                this.pending.shift()?.(msg.type === "ack" && msg.ok);
                break;
        }
    }
}
