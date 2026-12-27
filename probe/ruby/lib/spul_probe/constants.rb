# frozen_string_literal: true

module SpulProbe
  # Runs a block on a class or module as soon as it is defined, however it
  # comes to be loaded (require, Bootsnap, Zeitwerk or a C extension). Its
  # methods may not be defined yet, so the block prepends rather than
  # redefines: what is prepended comes first whenever a method arrives.
  module Constants
    # Watches one namespace for the constants waited for in it.
    module Watch
      def const_added(name)
        super
        Constants.added(self, name)
      end
    end

    # By name, each a list of [namespace, names inside it, block]. A
    # namespace is compared by identity only: a class of the application's may
    # have a `hash` or `==` of its own.
    @waiting = {}

    module_function

    # Yields the constant at `path` ("PG::Connection") now if it is there,
    # or once it is.
    def on(path, &block)
      wait(Object, path.split("::").map(&:to_sym), block)
    end

    def wait(scope, names, block)
      name, *rest = names
      if defined_in?(scope, name)
        found = scope.const_get(name, false)
        rest.empty? ? run(block, found) : wait(found, rest, block)
      else
        scope.singleton_class.prepend(Watch) unless scope.singleton_class.include?(Watch)
        (@waiting[name] ||= []) << [scope, rest, block]
      end
    end

    def added(scope, name)
      # An autoload is only a promise: loading it here would change the order
      # an application loads in.
      ready, others = (@waiting[name] || return).partition { |namespace, *| namespace.equal?(scope) }
      return if ready.empty? || !defined_in?(scope, name)

      found = scope.const_get(name, false)
      @waiting[name] = others
      ready.each do |_, rest, block|
        rest.empty? ? run(block, found) : wait(found, rest, block)
      end
    end

    def defined_in?(scope, name)
      scope.const_defined?(name, false) && !scope.autoload?(name, false)
    end

    # What fails here must not stop the application loading its library.
    def run(block, found)
      block.call(found)
    rescue StandardError => e
      warn("spul: the service probe could not instrument #{found}: #{e.message}")
    end
  end
end
