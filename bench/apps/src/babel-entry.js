import src from "../build/babel-input.js";

// What a page with <script type="text/babel"> pays per script: Babel standalone's default presets
// for script tags (React classic runtime + env).
let out = "";
let out2 = "";
globalThis.transform = function () {
  out = Babel.transform(src, { filename: "app.jsx", presets: [["react", { runtime: "classic" }], "env"], sourceType: "script" }).code;
};
// The React preset alone.
globalThis.transformReact = function () {
  out2 = Babel.transform(src, { filename: "app.jsx", presets: [["react", { runtime: "classic" }]], sourceType: "script" }).code;
};
globalThis.__check = function () {
  return "len=" + out.length + " hash=" + __hash(out) + " len2=" + out2.length + " hash2=" + __hash(out2);
};
