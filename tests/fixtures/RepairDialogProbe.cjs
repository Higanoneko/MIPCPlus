"use strict";
const assert = require("node:assert/strict");
const manual = process.argv[2] === "manual";
const service = "deviceServiceDependencyCheck";
const calls = [];
const l = { current: 0 };
let t = false, g = false, visible = false;
let buttons, timer, cleanup, dependencies;

const call = method => calls.push(method);
const dialog = next => { buttons = next; };
const s = seconds => { l.current = seconds; };
const count = s;
const m = () => buttons.onOK();
const window = {
    setInterval(callback, delay) {
        assert.equal(delay, 1000);
        assert.equal(timer, undefined);
        return timer = callback;
    },
    clearInterval(id) {
        if (timer === id) timer = undefined;
    },
};
function effect(setup, next) {
    if (dependencies && next.every((v, i) => v === dependencies[i])) return;
    cleanup?.();
    dependencies = next;
    cleanup = setup();
}

/*fixture*/

function open(kind) {
    dialog({ onOK: () => call(kind) });
    show(kind);
    t = visible;
    g = kind === service || kind === "checkUpdate";
    tip();
}
function advance(seconds) {
    for (let i = 0; i < seconds; i++) {
        timer?.();
        tip();
    }
}

open(service);
assert.equal(l.current, manual ? 0 : 9);
advance(8);
assert.deepEqual(calls, []);
advance(1);
assert.deepEqual(calls, manual ? [] : ["fix_smart_share_service"]);
if (!manual) process.exit(0);

advance(60);
assert.deepEqual(calls, []);
m();
open(service);
buttons.onCancel();
assert.deepEqual(calls.splice(0), ["fix_smart_share_service", "ignore_smart_share_service"]);

// 更新和服务提示切换时，visible 和 g 都为 true。即便旧回调已进入事件队列也不能确认。
open("checkUpdate");
advance(8);
const queued = timer;
open(service);
assert.equal(timer, undefined);
queued();
advance(12);
assert.deepEqual(calls, []);
open("checkUpdate");
assert.equal(l.current, 9);
advance(8);
assert.deepEqual(calls, []);
advance(1);
assert.deepEqual(calls.splice(0), ["checkUpdate"]);
open("driverManage");
assert.equal(l.current, 0);
advance(12);
assert.deepEqual(calls, []);
