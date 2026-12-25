// Deterministic host shim shared by both engines: a virtual-time timer queue and queueMicrotask.
// The host only provides console.log and performance.now.
(function (g) {
  "use strict";
  var clock = 0;
  var seq = 0;
  var timers = [];
  var active = new Map();

  function insert(t) {
    var lo = 0, hi = timers.length;
    while (lo < hi) {
      var mid = (lo + hi) >> 1, m = timers[mid];
      if (m.due < t.due || (m.due === t.due && m.seq < t.seq)) lo = mid + 1;
      else hi = mid;
    }
    timers.splice(lo, 0, t);
  }

  function schedule(fn, delay, args, interval) {
    var id = ++seq;
    delay = +delay;
    if (!(delay > 0)) delay = 0;
    var t = { id: id, seq: id, due: clock + delay, fn: fn, args: args, interval: interval ? delay : -1 };
    active.set(id, t);
    insert(t);
    return id;
  }

  function cancel(id) {
    var t = active.get(id);
    if (!t) return;
    active.delete(id);
    var i = timers.indexOf(t);
    if (i >= 0) timers.splice(i, 1);
  }

  g.setTimeout = function (fn, delay) {
    return schedule(fn, delay, Array.prototype.slice.call(arguments, 2), false);
  };
  g.setInterval = function (fn, delay) {
    return schedule(fn, delay, Array.prototype.slice.call(arguments, 2), true);
  };
  g.clearTimeout = cancel;
  g.clearInterval = cancel;

  g.__runOneTimer = function () {
    var t = timers.shift();
    if (!t) return false;
    if (t.due > clock) clock = t.due;
    if (t.interval >= 0) {
      t.seq = ++seq;
      t.due = clock + (t.interval > 0 ? t.interval : 1);
      insert(t);
    } else {
      active.delete(t.id);
    }
    if (typeof t.fn === "function") t.fn.apply(undefined, t.args);
    return true;
  };
  g.__pendingTimers = function () {
    return timers.length;
  };
  g.__virtualClock = function () {
    return clock;
  };

  // Deterministic Math.random (xorshift32), so that libraries drawing random keys behave alike.
  var rs = 0x2545f491;
  Math.random = function () {
    rs ^= rs << 13;
    rs ^= rs >>> 17;
    rs ^= rs << 5;
    return (rs >>> 0) / 4294967296;
  };

  if (typeof g.queueMicrotask !== "function") {
    g.queueMicrotask = function (f) {
      Promise.resolve().then(f);
    };
  }
  if (typeof g.performance === "undefined") {
    g.performance = { now: function () { return clock; } };
  }
  if (typeof g.globalThis === "undefined") g.globalThis = g;

  // FNV-1a over a string, as a short hex digest; used by the workloads' __check().
  g.__hash = function (s) {
    var h = 0x811c9dc5;
    for (var i = 0; i < s.length; i++) {
      h ^= s.charCodeAt(i);
      h = Math.imul(h, 0x01000193);
    }
    return (h >>> 0).toString(16);
  };
})(globalThis);
