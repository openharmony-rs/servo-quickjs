// A page as an LLM writes it with Vue and Element Plus from a CDN: both globals are loaded before.
const { createApp, reactive, ref } = Vue;

const rows = [];
for (let i = 0; i < 20; i++) {
  rows.push({ id: 1000 + i, name: "Customer " + i, region: ["North", "South", "East", "West"][i % 4], status: ["active", "pending", "closed"][i % 3], amount: (i * 1237.5) % 9000 });
}

__dom.installExtras();

const container = document.createElement("div");
container.id = "app";
document.body.appendChild(container);

globalThis.mount = function () {
  const app = createApp({
    setup() {
      const form = reactive({ owner: "Jordan Doe", status: "active", notify: true });
      const tab = ref("orders");
      const open = ref(false);
      return { form, tab, open, rows };
    },
    template: `<div>
  <el-tabs v-model="tab">
    <el-tab-pane label="Orders" name="orders">
      <el-table :data="rows" row-key="id">
        <el-table-column prop="id" label="ID" />
        <el-table-column prop="name" label="Customer" />
        <el-table-column prop="region" label="Region" />
        <el-table-column prop="status" label="Status" />
        <el-table-column prop="amount" label="Amount" />
      </el-table>
    </el-tab-pane>
    <el-tab-pane label="Settings" name="settings">Settings</el-tab-pane>
  </el-tabs>
  <el-form :model="form" label-width="120px">
    <el-form-item label="Owner"><el-input v-model="form.owner" /></el-form-item>
    <el-form-item label="Status">
      <el-select v-model="form.status">
        <el-option label="Active" value="active" />
        <el-option label="Pending" value="pending" />
      </el-select>
    </el-form-item>
    <el-form-item><el-switch v-model="form.notify" /></el-form-item>
    <el-button type="primary" @click="open = true">Save</el-button>
  </el-form>
  <el-dialog v-model="open" title="Saved">Saved.</el-dialog>
</div>`,
  });
  app.use(ElementPlus);
  app.mount(container);
};

globalThis.__check = function () {
  const html = __dom.serializeChildren(container);
  return "elements=" + __dom.countElements(container) + " len=" + html.length + " hash=" + __hash(html) + " exports=" + Object.keys(ElementPlus).length;
};
