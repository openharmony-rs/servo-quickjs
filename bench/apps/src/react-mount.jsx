import "./dom-stub.js";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { App, dispatchView } from "./react-app.jsx";
import { UPDATED_VIEW } from "./data.js";

let root = null;
const container = document.createElement("div");
container.id = "root";
document.body.appendChild(container);

globalThis.mount = function () {
  root = createRoot(container);
  flushSync(() => root.render(<App />));
};

globalThis.update = function () {
  flushSync(() => dispatchView({ type: "set", view: UPDATED_VIEW }));
};

globalThis.__check = function () {
  const html = __dom.serializeChildren(container);
  return "elements=" + __dom.countElements(container) + " len=" + html.length + " hash=" + __hash(html);
};
