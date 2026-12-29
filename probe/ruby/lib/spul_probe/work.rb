# frozen_string_literal: true

module SpulProbe
  # The service's pending work (`ServiceWork`), safe from any thread.
  class Work
    # Every interrupt, put off. Made once, and by identity: to make it, or to
    # copy one that is not, Ruby calls Object.hash, and lets an interrupt in
    # just before it is to be put off.
    NEVER = { Object => :never }.compare_by_identity.freeze

    # Set in a thread that makes many changes at once.
    TOGETHER = :spul_work_together

    # `changed` is called, on the thread that changed it, after each change.
    def initialize(periodic, &changed)
      @periodic = periodic
      @changed = changed
      @items = {}.compare_by_identity
      @lock = Mutex.new
    end

    # Adds an item. The proc this returns ends it, once.
    def add(kind, id, detail: nil, periodic: nil, queued: nil, trace_id: nil)
      item = { kind:, id:, detail:, periodic:, queued:, trace_id: }.compact.freeze
      key = Object.new
      Work.uninterrupted do
        @lock.synchronize { @items[key] = item }
        tell
      end
      lambda do
        Work.uninterrupted { tell if @lock.synchronize { @items.delete(key) } }
        nil
      end
    end

    # Makes every change the block makes here into one: each is told of with
    # all the work there is.
    def together
      Work.holding(TOGETHER, true) { yield }
    ensure
      tell
    end

    # Runs the block, with an item of work for as long as it runs. Nothing
    # that interrupts it, such as a timeout, leaves the item behind.
    def during(kind, id, **rest)
      finish = nil
      Work.uninterrupted { finish = add(kind, id, **rest) }
      yield
    ensure
      finish&.call
    end

    # Runs the block with what other threads raise in this one, or its end,
    # put off until after it.
    def self.uninterrupted(&) = Thread.handle_interrupt(NEVER, &)

    # Runs the block with `value` under `key` in the calling thread, and puts
    # back what was there. That is read before anything is to be put back, or
    # an interrupt in between would have nothing put back in its place.
    def self.holding(key, value)
      thread = Thread.current
      before = thread[key]
      begin
        thread[key] = value
        yield
      ensure
        thread[key] = before
      end
    end

    # Work the application declares, periodic when it has the name of the
    # service's periodic work.
    def declare(id, detail, &)
      id = id.to_s
      raise ArgumentError, "declare needs a non-empty id" if id.empty?

      rest = { detail: detail&.to_s, periodic: @periodic.include?(id) || nil }
      block_given? ? during("other", id, **rest, &) : add("other", id, **rest)
    end

    def items
      @lock.synchronize { @items.values }
    end

    private

    def tell
      @changed.call unless Thread.current[TOGETHER]
    end
  end
end
