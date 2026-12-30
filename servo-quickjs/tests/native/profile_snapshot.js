// A profile that SIGUSR2 asks for in the middle of the profiling run (__snapshot of bench/runner.c),
// which the runtime writes when it next enters a function: its last write replaces it, so the run
// leaves one profile, which counts early's calls once.
function early(n) { var s = 0; for (var i = 0; i < n; i++) s += i; return s; }
function late(n) { var s = 0; for (var i = 0; i < n; i++) s -= i; return s; }
var a = early(10000);
__snapshot();
var b = late(15000);
__out(a + " " + b);
