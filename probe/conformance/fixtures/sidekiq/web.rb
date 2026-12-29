# frozen_string_literal: true

# The shop's web server: it takes orders, and leaves the mail to Sidekiq,
# which is another process or, with EMBEDDED set, this one.

require_relative "jobs"
require "json"
require "puma"
require "puma/server"
require "sidekiq/api"

SETS = { "scheduled" => Sidekiq::ScheduledSet, "retry" => Sidekiq::RetrySet, "dead" => Sidekiq::DeadSet }.freeze

# The entry of a job, wherever it waits.
def entry(id) = SETS.values.lazy.filter_map { |set| set.new.find_job(id) }.first || Sidekiq::Queue.all.lazy.filter_map { |queue| queue.find_job(id) }.first

ROUTES = {
  "/orders" => ->(email:) { ReceiptJob.perform_async(email) },
  "/orders/slowly" => ->(email:) { OrderJob.perform_async(email) },
  "/reminders" => ->(email:, hours:) { ReminderJob.perform_in(hours * 3600, email) },
  "/reminders/soon" => ->(seconds:) { ReminderJob.perform_in(seconds, "ada@example.com") },
  "/reminders/at" => ->(email:, at:) { ReminderJob.perform_at(Time.at(at), email) },
  "/reminders/all" => lambda do |emails:, hours: nil|
    at = hours ? { "at" => Time.now.to_f + (hours * 3600) } : {}
    Sidekiq::Client.push_bulk("class" => ReminderJob, "args" => emails.map { |email| [email] }, **at)
  end,
  "/audits" => -> { AuditJob.perform_async },
  "/films" => ->(films:) { FilmsJob.perform_async(films) },
  "/held" => ->(hours: 0) { HeldJob.perform_in(hours * 3600) },
  "/parcels" => ->(hours:) { ParcelJob.perform_in(hours * 3600) },
  "/again" => ->(job:) { Sidekiq::Client.push("class" => ReceiptJob, "args" => ["ada@example.com"], "jid" => job) },
  "/unreachable" => lambda { |**given|
    nowhere = Sidekiq::RedisConnection.create(url: "redis://127.0.0.1:1", size: 1)
    given = given.transform_keys(job: "jid")
    Sidekiq::Client.new(pool: nowhere).push("class" => ReceiptJob, "args" => ["ada@example.com"], **given)
  },
  "/inventories" => -> { InventoryJob.perform_async },
  "/cards" => ->(email:) { CardJob.perform_later(email).job_id },
  "/letters" => ->(email:, hours: nil) { (hours ? LetterJob.set(wait: hours * 3600) : LetterJob).perform_later(email).then { |job| [job.job_id, job.provider_job_id] } },
  "/letters/all" => ->(emails:) { emails.map { |email| LetterJob.new(email) }.tap { |jobs| ActiveJob.perform_all_later(jobs) }.map(&:job_id) },
  "/inline" => ->(email:) { ReminderJob.perform_inline(email) },
  # What the shop's staff do on Sidekiq's pages.
  "/delete" => ->(job:) { entry(job).delete },
  "/move" => ->(job:, at:) { entry(job).reschedule(Time.at(at)) && nil },
  "/now" => ->(job:) { entry(job).add_to_queue && nil },
  "/retry" => ->(job:) { entry(job).retry && nil },
  "/kill" => ->(job:) { entry(job).kill && nil },
  "/clear" => ->(set: nil, queue: nil) { (set ? SETS.fetch(set).new : Sidekiq::Queue.new(queue)).clear },
  "/kill/all" => ->(set:) { SETS.fetch(set).new.kill_all && nil },
  "/retry/all" => ->(set:) { SETS.fetch(set).new.retry_all && nil },
  "/find" => ->(job:) { !entry(job).nil? }
}.freeze

app = lambda do |env|
  given = JSON.parse(env["rack.input"].read, symbolize_names: true)
  [200, { "content-type" => "application/json" }, [JSON.generate(job: ROUTES.fetch(env["PATH_INFO"]).call(**given))]]
end

if ENV["EMBEDDED"]
  Sidekiq.configure_embed do |config|
    config.queues = %w[mail default]
    config.concurrency = 2
    config.logger.level = Logger::WARN
  end.run
end
server = Puma::Server.new(app)
port = server.add_tcp_listener("127.0.0.1", 0).addr[1]
server.run
$stdout.write("listening #{port}\n")
$stdout.flush
sleep
