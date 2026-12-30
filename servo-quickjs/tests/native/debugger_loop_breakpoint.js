// A breakpoint set in a function while native code runs a loop of it (__breakpoint, with
// --debugger): native code hands the frame to the interpreter when the loop next polls for
// interrupts, and does not take it back while the function has breakpoints, so the breakpoint is
// hit within that call. It is set on every instruction of the function, and the first one hit sets
// 'stop', which ends the loop. Profiled without breakpoints, where arm() ends the loop itself.
var debug = __mode === 1 && typeof __breakpoint === "function";
function arm() {
    if (!debug)
        return 1;
    for (var pc = 0; pc < 400; pc++)
        __breakpoint(spin, pc, { stop: 1 });
    return 0;
}
function spin(n, at) {
    var stop = 0;
    for (var i = 0; i < n && !stop; i++) {
        if (i === at && arm())
            stop = 1;
    }
    return stop;
}
var r = 0;
for (var k = 0; k < 20; k++) r += spin(5000, __mode === 1 ? -1 : 1000);
__out(r + " " + spin(1e8, 1000) + " " + spin(1e8, 1000));
