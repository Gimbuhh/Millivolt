import test from "node:test";
import { JSDOM } from "jsdom";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { setImmediate as tick } from "node:timers/promises";
const read = file => readFileSync("dist/io.github.gimbuhh.millivolt.sdPlugin/" + file, "utf8");
test("only the combined plugin installs the starter profile", () => {
    const dir = "dist/with-profile/io.github.gimbuhh.millivolt.sdPlugin/";
    const file = "Millivolt.streamDeckProfile";
    const { Profiles, ...base } = JSON.parse(readFileSync(dir + "manifest.json", "utf8"));
    assert.deepEqual(base, JSON.parse(read("manifest.json")));
    assert.equal(Profiles.length, 1);
    assert.equal(Profiles[0].Name + ".streamDeckProfile", file);
    assert.equal(Profiles[0].AutoInstall, true);
    assert.equal(existsSync("dist/io.github.gimbuhh.millivolt.sdPlugin/" + file), false);
    assert.deepEqual(readFileSync(dir + file), readFileSync("profiles/" + file));
});
test("plugin includes the complete Lit license for the inspector", () => {
    const license = readFileSync("vendor/LIT-LICENSE.txt", "utf8").trim();
    assert.ok(license.startsWith("BSD 3-Clause License"));
    assert.ok(read("LICENSE.txt").includes(license));
});

for (const name of ["sensor", "profile", "overlay"]) test(name + " inspector loads inline and only writes settings on selection", async () => {
    const {window} = new JSDOM(read(name + ".html"), {runScripts:"outside-only",url:"https://localhost/"});
    const {document} = window;
    const sent = [];
    let socket;
    window.HTMLElement.prototype.scrollIntoView = () => {};
    window.WebSocket = class {
        constructor() {socket = this; queueMicrotask(() => this.onopen());}
        send(raw) {sent.push(JSON.parse(raw));}
    };
    window.eval(read("sdpi-components.js"));
    window.eval(read("inspector.js"));
    const settings = {profile:"id:mine",sensor:"cpu.temp_c",mode:"cycle",position:"middle"};
    window.connectElgatoStreamDeckSocket("1234","test","registerPropertyInspector", JSON.stringify({application:{language:"en"}}),
        JSON.stringify({action:"io.github.gimbuhh.millivolt."+name,context:"test",device:"dev",payload:{settings}}));
    await tick();
    if (name === "profile") {
        socket.onmessage({data:JSON.stringify({event:"sendToPropertyInspector",payload:{event:"profiles",
            groups:[{label:"Saved",profiles:[{label:"<test>",profile_id:"mine"}]},
                {label:"Presets",profiles:[{label:"Balanced",profile_id:"preset"}]}]}})});
        assert.equal(document.querySelector("#position input:checked").value,"middle");
        assert.ok(document.body.textContent.includes("<test>"));
    }
    const field = name === "overlay" ? "mode" : name;
    assert.equal(document.querySelector("#"+field+" input:checked").value,settings[field]);
    assert.equal(document.querySelectorAll("select,sdpi-select").length,0);
    assert.deepEqual(sent.map(m=>m.event),name === "profile" ? ["registerPropertyInspector","sendToPlugin"] : ["registerPropertyInspector"]);
    if(name==="profile") assert.deepEqual(sent[1].payload,{event:"profiles"});
    if (name === "overlay") assert.ok(document.getElementById("visibility-options").hidden);
    const first = document.querySelector("#"+field+" input");
    first.click();
    await tick();
    assert.equal(sent.at(-1).event,"setSettings");
    assert.deepEqual(sent.at(-1).payload,{...settings,[field]:first.value});
    if (name === "profile") {
        assert.equal(document.querySelector("#profileMode :checked").value, "fixed");
        document.querySelector('#profileMode input[value="current"]').click();
        await tick();
        assert.equal(sent.at(-1).payload.profileMode, "current");
        assert.ok(document.getElementById("fixed-options").hidden);
        document.querySelector('#profileMode input[value="cycle"]').click();
        await tick();
        assert.equal(document.getElementById("cycle-options").hidden, false);
        document.querySelector('#cycleSlots input[value="stock"]').click();
        await tick();
        assert.deepEqual(sent.at(-1).payload.cycleSlots, ["fav:0", "fav:1", "fav:2"]);
        assert.equal(sent.at(-1).payload.profile, first.value);
        const box = value => document.querySelector('#cycleSlots input[value="' + value + '"]');
        for (const slot of ["fav:0", "fav:1", "fav:2", "id:mine", "id:preset"]) {
            box(slot).click();
            await tick();
        }
        assert.deepEqual(sent.at(-1).payload.cycleSlots, ["id:mine", "id:preset"]);
        assert.match(document.getElementById("cycle-hint").textContent, /2 profiles/);
        assert.equal(box("fav:0-or-stock"), null);
        document.getElementById("refresh-cycle").click();
        await tick();
        assert.equal(sent.at(-1).event, "sendToPlugin");
    }
    if (name === "sensor") {
        assert.equal(document.querySelectorAll("#sensor input").length, 14);
        assert.equal(document.querySelector("#display :checked").value, "graph");
        assert.equal(document.querySelector("#color :checked").value, "auto");
        assert.equal(document.getElementById("value-position-options").hidden, false);
        assert.equal(document.getElementById("history-options").hidden, false);
        assert.match(document.getElementById("scale").textContent, /^Graph /);
        document.querySelector('#color input[value="purple"]').click();
        await tick();
        assert.equal(sent.at(-1).payload.color, "purple");
        document.querySelector('#display input[value="backdrop"]').click();
        await tick();
        assert.equal(sent.at(-1).payload.display, "backdrop");
        assert.equal(document.getElementById("value-position-options").hidden, true);
        assert.equal(document.getElementById("history-options").hidden, false);
        assert.equal(document.getElementById("gauge-options").hidden, true);
        assert.match(document.getElementById("scale").textContent, /^Graph /);
        document.querySelector('#display input[value="gauge"]').click();
        await tick();
        assert.equal(sent.at(-1).payload.display, "gauge");
        assert.equal(document.getElementById("value-position-options").hidden, true);
        assert.equal(document.getElementById("history-options").hidden, true);
        assert.match(document.getElementById("scale").textContent, /^Gauge /);
        assert.equal(document.getElementById("gauge-options").hidden, false);
        assert.equal(document.querySelector("#gaugeTitle :checked").value, "bottom");
        document.querySelector('#gaugeTitle input[value="top"]').click();
        await tick();
        assert.equal(sent.at(-1).payload.gaugeTitle, "top");
        document.querySelector('#display input[value="graph"]').click();
        await tick();
        assert.equal(document.getElementById("value-position-options").hidden, false);
        assert.equal(document.getElementById("history-options").hidden, false);
        assert.equal(document.querySelector("#history :checked").value, "30");
        document.querySelector('#history input[value="60"]').click();
        await tick();
        assert.equal(sent.at(-1).payload.history, "60");
        assert.equal(document.querySelector("#valuePosition :checked").value, "bottom");
        document.querySelector("#valuePosition input").click();
        await tick();
        assert.equal(sent.at(-1).payload.valuePosition, "top");
        document.querySelector('#valuePosition input[value="middle"]').click();
        await tick();
        assert.equal(sent.at(-1).payload.valuePosition, "middle");
        const bottom = document.getElementById("bottom"), top = document.getElementById("top");
        const change = () => top.dispatchEvent(new window.Event("change"));
        assert.equal(document.getElementById("gauge-options").hidden, true);
        assert.equal(bottom.type, "text");
        assert.equal(top.inputMode, "decimal");
        const count = sent.length;
        bottom.value = "30";
        bottom.dispatchEvent(new window.Event("change"));
        bottom.dispatchEvent(new window.FocusEvent("blur", { relatedTarget: top }));
        assert.equal(document.getElementById("error").hidden, true);
        assert.equal(sent.length, count);
        top.value = "30";
        change();
        await tick();
        assert.equal(sent.length, count);
        assert.equal(document.getElementById("error").hidden, false);
        top.value = "100";
        change();
        await tick();
        assert.deepEqual(sent.at(-1).payload.ranges, { "gpu.temp_c": { bottom: 30, top: 100 } });
        document.querySelectorAll("#sensor input")[1].click();
        assert.equal(bottom.value, "");
        first.click();
        assert.equal(bottom.value, "30");
        bottom.value = "30,5";
        top.value = "invalid";
        change();
        await tick();
        assert.equal(document.getElementById("error").hidden, false);
        top.value = "100";
        change();
        await tick();
        assert.deepEqual(sent.at(-1).payload.ranges, { "gpu.temp_c": { bottom: 30.5, top: 100 } });
        document.getElementById("auto").click();
        await tick();
        assert.deepEqual(sent.at(-1).payload.ranges, {});
    }
    if (name === "overlay") {
        assert.equal(document.getElementById("visibility-options").hidden, false);
        const boxes = [...document.querySelectorAll("#visibility input")];
        assert.equal(boxes.length, 3);
        assert.ok(boxes.every(box => box.checked && !box.disabled));
        boxes[1].click();
        await tick();
        assert.equal(sent.at(-1).payload.skip, "in_games_only");
        assert.ok(boxes[0].disabled && boxes[2].disabled);
        boxes[0].click();
        assert.ok(boxes[0].checked);
        boxes[1].click();
        await tick();
        assert.equal(sent.at(-1).payload.skip, "");
        assert.ok(boxes.every(box => box.checked && !box.disabled));
    }
    window.close();
});
