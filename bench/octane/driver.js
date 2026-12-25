// Runs every loaded Octane benchmark a fixed number of times: __iters is "n,n,..." in the order
// of the benchmarks. Octane checks its own results and throws when one is wrong.
var print = function () {};
var __ran = [];

function run() {
    var list = __iters.split(","), index = 0;
    var suites = BenchmarkSuite.suites;
    for (var s = 0; s < suites.length; s++) {
        var benchmarks = suites[s].benchmarks;
        for (var k = 0; k < benchmarks.length; k++) {
            var benchmark = benchmarks[k], count = +list[index++];
            BenchmarkSuite.ResetRNG();
            benchmark.Setup();
            for (var n = 0; n < count; n++) benchmark.run();
            benchmark.TearDown();
            __ran.push(benchmark.name + "*" + count);
        }
    }
}

function __check() {
    return __ran.join(" ");
}
