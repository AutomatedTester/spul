# frozen_string_literal: true

# A Rails application with a job on Solid Queue, in the database at
# DATABASE_URL. `ruby rails_app.rb web` makes the tables, then does what it
# reads, line by line; `ruby rails_app.rb jobs` is its bin/jobs, once it has
# read a line.

$stdout.sync = true
require "rails"
require "active_record/railtie"
require "active_job/railtie"
require "solid_queue"
require "tmpdir"

class App < Rails::Application
  config.load_defaults 8.1
  config.root = Dir.mktmpdir
  config.eager_load = false
  config.logger = Logger.new(File::NULL)
  config.active_job.queue_adapter = :solid_queue
  config.solid_queue.supervisor_pidfile = nil
end
App.initialize!

class ReceiptJob < ActiveJob::Base
  class ProviderDown < StandardError; end

  retry_on ProviderDown, wait: 10.minutes, attempts: 2

  def perform(fails: false)
    raise ProviderDown, "the provider is down" if fails && executions == 1

    ActiveRecord::Base.connection.select_value("SELECT 'sent'")
  end
end

class NoteJob < ActiveJob::Base
  retry_on RuntimeError, wait: 5.seconds, jitter: 0
  discard_on ActiveJob::DeserializationError

  def perform(*, again: false)
    raise "not yet" if again && executions == 1
  end
end

class OnceJob < ActiveJob::Base
  limits_concurrency key: ->(name) { name }, on_conflict: :discard

  def perform(_name) = nil
end

# Fails unless SQLite, in the process of the job, has the session's time.
class TimeJob < ActiveJob::Base
  def perform
    now = ActiveRecord::Base.connection.select_value("SELECT datetime('now')")
    raise "it is #{now}" unless now.start_with?("2000-01-01")
  end
end

# Its second step fails, and it goes on from there five seconds later.
class StepsJob < ActiveJob::Base
  include ActiveJob::Continuable

  def perform
    step(:one) { nil }
    step(:two) { raise "the provider is down" if resumptions.zero? }
  end
end

# A record that is deleted by the time its job runs.
class Gone
  include GlobalID::Identification

  def id = 1
  def self.find(_id) = raise("no such record")
end

case ARGV.first
when "web"
  ActiveRecord::Schema.verbose = false
  load "#{Gem.loaded_specs["solid_queue"].full_gem_path}/lib/generators/solid_queue/install/templates/db/queue_schema.rb"
  puts "ready"
  while (line = $stdin.gets)
    eval(line)
    puts "did it"
  end
when "jobs"
  # Looks for jobs more often than it would by itself, on real time, unless
  # EVERY says how many seconds to leave between two looks.
  often = { "dispatchers" => [{ "polling_interval" => ENV.fetch("EVERY", 0.1).to_f }], "workers" => [{ "polling_interval" => ENV.fetch("EVERY", 0.05).to_f }] }
  File.write(queue = App.root.join("queue.yml"), often.to_yaml)
  options = { mode: ENV.fetch("MODE", "fork"), config_file: queue, skip_recurring: true }
  if ENV["RECURRING"]
    File.write(tasks = App.root.join("recurring.yml"), { Rails.env => { "note" => { "class" => "NoteJob", "schedule" => "every second" } } }.to_yaml)
    options.update(skip_recurring: false, recurring_schedule_file: tasks)
  end
  puts "loaded"
  $stdin.gets # Until the web server has made the tables.
  SolidQueue::Supervisor.start(**options)
end
