import "./dom-stub.js";
import { useState } from "react";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { Button, Form, Input, Modal, Select, Table, Tabs } from "antd";
import { makeRows, formatMoney, ALL_STATUSES, STATUS_LABEL } from "./data.js";

const rows = makeRows(20, 42);
const columns = [
  { title: "ID", dataIndex: "id", key: "id" },
  { title: "Customer", dataIndex: "name", key: "name" },
  { title: "Region", dataIndex: "region", key: "region" },
  { title: "Status", dataIndex: "status", key: "status", render: (s) => STATUS_LABEL[s] },
  { title: "Amount", dataIndex: "amount", key: "amount", render: (v) => formatMoney(v) },
];

function Page() {
  const [open, setOpen] = useState(false);
  return (
    <div>
      <Tabs
        defaultActiveKey="orders"
        items={[
          { key: "orders", label: "Orders", children: <Table rowKey="id" columns={columns} dataSource={rows} pagination={false} /> },
          { key: "settings", label: "Settings", children: <p>Settings</p> },
        ]}
      />
      <Form layout="vertical" initialValues={{ owner: "Jordan Doe", status: "active" }}>
        <Form.Item label="Owner" name="owner" rules={[{ required: true }]}>
          <Input />
        </Form.Item>
        <Form.Item label="Status" name="status">
          <Select options={ALL_STATUSES.map((s) => ({ value: s, label: STATUS_LABEL[s] }))} />
        </Form.Item>
        <Button type="primary" onClick={() => setOpen(true)}>
          Save
        </Button>
      </Form>
      <Modal open={open} title="Saved" onCancel={() => setOpen(false)}>
        Saved.
      </Modal>
    </div>
  );
}

__dom.installExtras();

const container = document.createElement("div");
container.id = "root";
document.body.appendChild(container);

globalThis.mount = function () {
  const root = createRoot(container);
  flushSync(() => root.render(<Page />));
};

globalThis.__check = function () {
  const html = __dom.serializeChildren(container);
  return "elements=" + __dom.countElements(container) + " len=" + html.length + " hash=" + __hash(html) + " styles=" + document.head.getElementsByTagName("style").length;
};
