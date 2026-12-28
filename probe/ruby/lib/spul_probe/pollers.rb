# frozen_string_literal: true

require_relative "clock"
require_relative "constants"

module SpulProbe
  # Solid Queue's dispatcher moves jobs that are due to where its workers find
  # them, and each looks for its own once in a while, on real time. A test
  # that moves the clock to when a job is due would wait for both. So once the
  # clock has moved, whatever polls in this process looks at once, and then
  # often for a while: a worker cannot tell when the dispatcher, which may be
  # another process, has a job for it.
  module Pollers
    # How long to look often after the clock has moved: ample for a dispatcher
    # to move what is due. Later than that, the queue's own pace finds it.
    A_WHILE_S = 5.0
    OFTEN_S = 0.05

    class << self
      # The clock has moved.
      def look(now = Clock.real_monotonic)
        @moved_at = now
        @lock.synchronize { @polling.dup }.each { |poller| wake(poller) }
      end

      # How long a poller waits that would wait `time`, and that looks every
      # `interval` when it has nothing to do. A longer wait is not for jobs: a
      # worker with no room for one is woken when it has.
      def nap(time, interval = time, now = Clock.real_monotonic)
        moved_at = @moved_at
        return time if !moved_at || now - moved_at >= A_WHILE_S || time > interval

        [time, OFTEN_S].min
      end

      def add(poller) = @lock.synchronize { @polling << poller }

      def remove(poller) = @lock.synchronize { @polling.delete_if { |one| one.equal?(poller) } }

      def during(poller)
        add(poller)
        yield
      ensure
        remove(poller)
      end

      # The parent's pollers do not run in a forked child.
      def after_fork
        @lock = Mutex.new
        @polling = []
        @moved_at = nil
      end

      def install
        Constants.on("SolidQueue::Processes::Poller") { |poller| poller.prepend(Poller) }
      end
    end

    # The clock has moved whether or not this one can be woken: it looks by
    # itself in time.
    def self.wake(poller)
      poller.wake_up
    rescue StandardError
      nil
    end
    private_class_method :wake

    after_fork

    module Poller
      private

      def start_loop = Pollers.during(self) { super }

      def interruptible_sleep(time) = super(Pollers.nap(time, polling_interval))
    end
  end
end
