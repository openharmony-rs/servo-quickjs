// Run before ../native_kernels.js, the test of the native kernels (Q86), so that it only defines
// its library (globalThis.NK), for kernel_sha256.js.
globalThis.NK_LIBRARY_ONLY = true;
