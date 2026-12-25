import { createApp } from "vue";
import { components, state } from "./vue-app-def.js";
import { UPDATED_VIEW } from "./data.js";
import { parts } from "vue-parts";

for (const k in parts) Object.assign(components[k], parts[k]);

const container = document.createElement("div");
container.id = "app";
document.body.appendChild(container);
let app = null;

globalThis.mount = function () {
  app = createApp(components.App);
  app.mount(container);
};

globalThis.update = function () {
  state.view = { ...UPDATED_VIEW };
};

globalThis.__check = function () {
  const html = __dom.serializeChildren(container);
  return "elements=" + __dom.countElements(container) + " len=" + html.length + " hash=" + __hash(html);
};
