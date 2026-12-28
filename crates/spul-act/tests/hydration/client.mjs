// What the page runs. A framework's own code starts some time after it has
// loaded, in a task of its own, and so does this.
import { hydrateRoot } from "react-dom/client";
import { createElement } from "react";
import { App } from "./app.mjs";

const never = document.body.textContent.includes("Never") && new Promise(() => {});
const rows = Number(document.body.dataset.rows);
const channel = new MessageChannel();
const start = performance.now() + 150;
channel.port1.onmessage = () => {
  if (performance.now() < start) channel.port2.postMessage(null);
  else hydrateRoot(document, createElement(App, { reviews: Promise.resolve("4.5"), never, rows }));
};
channel.port2.postMessage(null);
