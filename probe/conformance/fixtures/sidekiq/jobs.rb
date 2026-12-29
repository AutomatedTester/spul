# frozen_string_literal: true

# The shop's jobs, as its web server and its worker both load them. Nothing
# here knows of Spul.

ENV["BUNDLE_GEMFILE"] = File.expand_path("../../../ruby/Gemfile", __dir__)
require "bundler/setup"
require "active_job"
require "sidekiq"
require "active_job/queue_adapters/sidekiq_adapter"

class ReceiptJob
  include Sidekiq::Job

  sidekiq_options queue: "mail", retry: 1
  sidekiq_retry_in { 60 }

  def perform(email) = email.start_with?("bounces") && raise("the mailbox does not exist")
end

class ReminderJob
  include Sidekiq::Job

  sidekiq_options queue: "mail"

  def perform(_email) = nil
end

# Tried once only.
class AuditJob
  include Sidekiq::Job

  sidekiq_options retry: false

  def perform = raise("the auditor is away")
end

# Leaves the receipt to another job.
class OrderJob
  include Sidekiq::Job

  def perform(email) = ReceiptJob.perform_async(email)
end

# Gives its thread to others between two of its films, and goes on later.
class FilmsJob
  include Sidekiq::Job
  include Sidekiq::Job::Iterable

  def build_enumerator(films, cursor:) = array_enumerator(films, cursor:)

  # Longer, on real time, than a job may run at a stretch.
  def each_iteration(_film, *) = IO.select(nil, nil, nil, 0.3)
end

# One that the shop's own middleware lets nobody queue to run at once.
class HeldJob
  include Sidekiq::Job

  def perform = nil
end

# One of which the shop's own middleware tells the staff, once it goes out.
class ParcelJob
  include Sidekiq::Job

  def perform = nil
end

# Takes longer, on real time, than Sidekiq waits for a job when it stops.
class InventoryJob
  include Sidekiq::Job

  def perform = IO.select(nil, nil, nil, 30)
end

class Holding
  include Sidekiq::ClientMiddleware

  def call(_name, job, _queue, _pool)
    ReminderJob.perform_async("staff@example.com") if job["class"] == "ParcelJob" && !job["at"]
    job["class"] == "HeldJob" && !job["at"] ? false : yield
  end
end

# What the shop's worker does with letters before Active Job has them.
class Sorting
  include Sidekiq::ServerMiddleware

  def call(_instance, job, _queue)
    to = job["wrapped"].to_s == "LetterJob" ? job["args"].first["arguments"].first : ""
    raise "the address is not readable" if to.start_with?("smudged")

    yield unless to.start_with?("moved")
  end
end

# The same jobs through Active Job.
class LetterJob < ActiveJob::Base
  self.queue_adapter = :sidekiq
  queue_as :letters
  sidekiq_options retry: 1
  sidekiq_retry_in { 60 }

  def perform(email) = email.start_with?("bounces") && raise("the mailbox does not exist")
end

# An application can have an adapter of its own.
class PostAdapter
  def enqueue(job) = ActiveJob::QueueAdapters::SidekiqAdapter.new.enqueue(job)

  def enqueue_at(job, time) = ActiveJob::QueueAdapters::SidekiqAdapter.new.enqueue_at(job, time)
end

class CardJob < LetterJob
  self.queue_adapter = PostAdapter.new
end

ActiveJob::Base.logger = nil
hold = ->(chain) { chain.add(Holding) }
Sidekiq.configure_client do |config|
  config.client_middleware(&hold)
  config.logger.level = Logger::WARN
end
Sidekiq.configure_server do |config|
  config.client_middleware(&hold)
  config.server_middleware { |chain| chain.add(Sorting) }
  config[:max_iteration_runtime] = 0.2
  # So seldom that only the clock's moves make it look in time.
  config[:average_scheduled_poll_interval] = 600
  # The suite waits for this line of every service. A web server has its own.
  config.on(:startup) { $stdout.write("listening 0\n") && $stdout.flush } unless ENV["EMBEDDED"]
end
