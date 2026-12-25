// Compiles the Vue dashboard's templates to render functions, one module per component, as a Vite
// production build of single-file components does (compiler-dom in module mode with hoisting,
// cached handlers and, by default on the server, static stringification).
import fs from "node:fs";
import { compile } from "@vue/compiler-dom";
import { templates } from "./src/vue-templates.js";

fs.mkdirSync("build/vue-render", { recursive: true });
let index = "";
for (const [name, tpl] of Object.entries(templates)) {
  const { code } = compile(tpl, { mode: "module", prefixIdentifiers: true, hoistStatic: true, cacheHandlers: true });
  fs.writeFileSync("build/vue-render/" + name + ".js", code);
  index += 'import { render as ' + name + ' } from "./' + name + '.js";\n';
}
index += "export const parts = {" + Object.keys(templates).map((n) => n + ": { render: " + n + " }").join(", ") + "};\n";
fs.writeFileSync("build/vue-render/index.js", index);
