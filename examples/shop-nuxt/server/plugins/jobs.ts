export default defineNitroPlugin((nitroApp) => {
  useJobs().catch((error) => {
    // Orders could not be placed, so let whatever runs the server start it again.
    console.error('The job queue did not start:', error)
    process.exit(1)
  })

  nitroApp.hooks.hook('close', async () => {
    await stopJobs()
    await closeDb()
  })
})
