// Says when this machine stood still, and how busy its processors were.
import { cpus } from "node:os";
const used = () => cpus().reduce(([b, a], { times: t }) => [b + t.user + t.sys + t.irq, a + t.user + t.sys + t.irq + t.idle], [0, 0]);
let last = performance.now();
let before = used();
setInterval(() => {
  const now = performance.now();
  if (now - last > 600) console.log(`GAP ${new Date().toISOString()} ms=${Math.round(now - last - 100)}`);
  last = now;
}, 100);
setInterval(() => {
  const now = used();
  console.log(`CPU ${new Date().toISOString()} busy ${Math.round((100 * (now[0] - before[0])) / (now[1] - before[1]))}%`);
  before = now;
}, 2_000);
