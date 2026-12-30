// A function profiled, then given breakpoints, which it still has when the profile is written
// (__breakpoint, with --debugger): the operands of the instructions they replace are not read as
// instructions.
function f() { var x = 0x7ffffffe, y = 0x7fffffff; return x + y + 0x7ffffff0; }
var r = 0, set = 0;
for (var i = 0; i < 1000; i++) r += f();
if (typeof __breakpoint === "function") {
    for (var pc = 0; pc < 64; pc++) {
        if (__breakpoint(f, pc))
            set++;
    }
}
__out(r + " " + (set > 0));
