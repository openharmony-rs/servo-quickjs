import { renderToString } from "../node_modules/react-dom/cjs/react-dom-server-legacy.browser.production.js";
import { App } from "./react-app.jsx";
import { UPDATED_VIEW } from "./data.js";

let html = "";
let html2 = "";

globalThis.render = function () {
  html = renderToString(<App />);
};

globalThis.render2 = function () {
  html2 = renderToString(<App initialView={UPDATED_VIEW} />);
};

globalThis.__check = function () {
  return "len=" + html.length + " hash=" + __hash(html) + " len2=" + html2.length + " hash2=" + __hash(html2);
};
