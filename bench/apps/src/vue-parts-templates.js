import { templates } from "./vue-templates.js";
export const parts = {};
for (const k in templates) parts[k] = { template: templates[k] };
