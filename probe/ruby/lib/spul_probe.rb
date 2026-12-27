# frozen_string_literal: true

# Loads Spul's service probe into a Ruby service, before the application:
# Spul puts this directory first on RUBYLIB and adds -rspul_probe to
# RUBYOPT. See spec/probe.md, "Service probes".
#
# The probe uses core Ruby and its socket library only. A library that
# Ruby ships as a default gem (json, date, uri, timeout, securerandom and
# most others) must not be required here: that activates the version Ruby
# came with, and Bundler then refuses a Gemfile.lock that names another.

require_relative "spul_probe/service"

# What an application calls to tell the probe what it cannot see. The
# constant is only there under Spul, so an application checks for it:
#
#   finished = SpulProbe.declare("price-refresh") if defined?(SpulProbe)
module SpulProbe
  # Declares work the probe cannot see for itself, such as a message the
  # service waits on. With a block, it is work while the block runs.
  # Without one, calling the proc this returns ends it. Work declared with
  # the name of one of the service's `periodic` entries in spul.toml is
  # periodic: settling never waits for it.
  def self.declare(id, detail: nil, &)
    probe = Service.current
    return probe.work.declare(id, detail, &) if probe&.connected?

    block_given? ? yield : -> {}
  end

  # A job on a queue the service runs, such as a row in a jobs table. Call
  # `queued` once it is queued, and run it inside `run`, which may be in
  # another process of the service:
  #
  #   SpulProbe.job("mail", "send-receipt", order.id).queued
  #   SpulProbe.job("mail", "send-receipt", id).run { deliver(id) }
  def self.job(queue, kind, id) = Job.new(queue, kind, id)

  # Whether the service runs under Spul with its probe connected.
  def self.connected? = Service.current&.connected? || false
end

SpulProbe::Service.start
