// Runs the shop's background jobs, in a process beside the web server.
import { queue } from "@/jobs/queue";
import { work } from "@/jobs/work";

const boss = queue({ supervise: true, useListenNotify: true });
await boss.start();
await work(boss);
console.log("Waiting for jobs");

for (const signal of ["SIGINT", "SIGTERM"] as const) {
  process.once(signal, async () => {
    await boss.stop();
    process.exit(0);
  });
}
