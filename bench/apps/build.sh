#!/bin/sh
# build.sh OUT: installs the libraries of package-lock.json and builds the application workloads into OUT.
set -e
out=$(mkdir -p "$1" && cd "$1" && pwd)
cd "$(dirname "$0")"
npm ci --no-audit --no-fund
mkdir -p build

ESB="npx esbuild --bundle --format=iife --platform=browser --define:process.env.NODE_ENV=\"production\" --minify --target=es2020 --jsx=automatic --log-level=warning"

# React: client mount on the DOM stub, and server rendering of the same app.
$ESB src/react-mount.jsx --outfile="$out/react-mount.js"
$ESB src/react-ssr.jsx --outfile="$out/react-ssr.js"

# Vue with runtime template compilation, as a CDN page: DOM stub + vue.global.prod.js verbatim + app.
$ESB src/dom-stub.js --outfile=build/dom-stub.min.js
$ESB src/vue-entry.js --alias:vue=./src/vue-global-shim.js --alias:vue-parts=./src/vue-parts-templates.js --outfile=build/vue-template-app.js
{ cat build/dom-stub.min.js; echo; cat node_modules/vue/dist/vue.global.prod.js; echo; cat build/vue-template-app.js; } > "$out/vue-template.js"

# Vue with templates precompiled to render functions and the runtime-only build, as a Vite build.
node build-vue-precompiled.mjs
$ESB src/vue-precompiled.js --alias:vue-parts=./build/vue-render/index.js \
  --define:__VUE_OPTIONS_API__=true --define:__VUE_PROD_DEVTOOLS__=false \
  --define:__VUE_PROD_HYDRATION_MISMATCH_DETAILS__=false --outfile="$out/vue-precompiled.js"

# Babel standalone as served by a CDN (babel.min.js verbatim) + the JSX source and the transform calls.
node -e 'const fs=require("fs");fs.writeFileSync("build/babel-input.js","export default "+JSON.stringify(fs.readFileSync("src/babel-input.jsx","utf8"))+";\n")'
$ESB src/babel-entry.js --outfile=build/babel-app.js
{ cat node_modules/@babel/standalone/babel.min.js; echo; cat build/babel-app.js; } > "$out/babel-jsx.js"

# Ant Design page (Form, Table, Tabs, Modal with React), bundled; mounts on the DOM stub.
$ESB src/antd-entry.jsx --outfile="$out/antd.js"

# Element Plus full build as served by a CDN: DOM stub + vue.global.prod.js + index.full.min.js + app.
$ESB src/element-plus-app.js --outfile=build/element-plus-app.js
{ cat build/dom-stub.min.js; echo; cat node_modules/vue/dist/vue.global.prod.js; echo; cat node_modules/element-plus/dist/index.full.min.js; echo; cat build/element-plus-app.js; } > "$out/element-plus.js"

cp prelude.js "$out/prelude.js"
