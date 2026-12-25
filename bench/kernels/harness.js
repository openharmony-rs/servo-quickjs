// Runs the kernels of KERNELS a fixed number of times. Globals: __only (comma list of names,
// all when absent) and __reps. run() is the measured phase, __check() gives the checksums.
var __results = [];

function run() {
    var only = typeof __only === "string" && __only ? __only.split(",") : null;
    var reps = typeof __reps === "number" ? __reps : 1;
    for (var k = 0; k < KERNELS.length; k++) {
        var kernel = KERNELS[k];
        if (only && only.indexOf(kernel.name) < 0) continue;
        var state = kernel.setup(), first, last;
        for (var r = 0; r < reps; r++) {
            last = kernel.run(state);
            if (r === 0) first = last;
        }
        __results.push(kernel.name + "=" + first + "/" + last);
    }
}

function __check() {
    return __results.join(" ");
}
