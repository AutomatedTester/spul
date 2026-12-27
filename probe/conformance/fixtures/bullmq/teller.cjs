// Runs in a process that BullMQ starts for it: tells the shop that a job is done.

module.exports = async (job) => {
  await fetch(`${job.data.shop}/told`, { method: "POST", body: "{}" });
};
