# frozen_string_literal: true

module SpulProbe
  # Prepends a module to a class whose methods other libraries wrap too, by
  # the older way: they alias the method, then define it again to call the
  # alias. An alias made after a prepend is of the prepended method, whose
  # `super` is by then the library's, which calls the alias: without end. So
  # such an alias is made to be of the class's own method, as it would have
  # been without the probe.
  module Wrapping
    module Aliases
      private

      def method_added(name)
        super
        Wrapping.added(self, name)
      end
    end

    module SingletonAliases
      private

      def singleton_method_added(name)
        super
        Wrapping.added(singleton_class, name)
      end
    end

    # The modules prepended to each class.
    @wrappers = {}.compare_by_identity

    module_function

    # `target` may be the singleton class of a class or module.
    def wrap(target, wrapper)
      (@wrappers[target] ||= []) << wrapper
      if target.singleton_class?
        target.prepend(wrapper, SingletonAliases)
      else
        target.prepend(wrapper)
        target.singleton_class.prepend(Aliases)
      end
    end

    def added(target, name)
      # A subclass of it has the hook too.
      return unless @wrappers.key?(target)

      method = target.instance_method(name)
      return if method.original_name == name || !ours?(target, method)

      own = target.instance_method(method.original_name)
      own = own.super_method while own && ours?(target, own)
      return unless own

      visibility = %i[private protected].find { |kind| target.send("#{kind}_method_defined?", name) }
      target.send(:remove_method, name)
      target.define_method(name, own)
      target.send(visibility, name) if visibility
    end

    def ours?(target, method)
      place = method.source_location
      place && @wrappers[target].any? do |wrapper|
        wrapper.instance_methods(false).concat(wrapper.private_instance_methods(false))
               .any? { |name| wrapper.instance_method(name).source_location == place }
      end
    end
  end
end
