// `vue` for the runtime-compiling workload: the global of vue.global.prod.js, loaded before.
const V = globalThis.Vue;
export const { computed, createApp, inject, onMounted, provide, reactive, ref, watch } = V;
