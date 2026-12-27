# frozen_string_literal: true

require "minitest/autorun"
require_relative "../lib/spul_probe/wrapping"

# A method that both the probe and another library wrap.
class WrappingTest < Minitest::Test
  module Loud
    def say(word) = "#{super}!"

    private

    def initialize(*) = (super; @loud = true)
  end

  def speaker
    Class.new do
      def initialize(name) = @name = name
      def say(word) = "#{@name}: #{word}"
    end
  end

  # As a library does that wraps a method by an alias of it.
  def rewrap(target)
    target.class_eval do
      alias_method :say_alone, :say
      def say(word) = say_alone("#{word}, #{word}")
      alias_method :initialize_alone, :initialize
      def initialize(name) = initialize_alone(name.upcase)
    end
  end

  def test_a_library_may_alias_a_method_the_probe_wraps
    target = speaker
    SpulProbe::Wrapping.wrap(target, Loud)
    rewrap(target)
    assert_equal "ANN: hi, hi!", target.new("Ann").say("hi")
    assert_equal "ANN: hi", target.new("Ann").say_alone("hi")
    assert_raises(NoMethodError) { target.new("Ann").initialize_alone("Bob") }
  end

  def test_two_libraries_may
    target = speaker
    SpulProbe::Wrapping.wrap(target, Loud)
    rewrap(target)
    target.class_eval do
      alias_method :say_twice, :say
      def say(word) = say_twice(word.capitalize)
    end
    assert_equal "ANN: Hi, Hi!", target.new("Ann").say("hi")
  end

  def test_a_class_wrapped_before_its_methods_are_defined
    target = Class.new
    SpulProbe::Wrapping.wrap(target, Loud)
    target.class_eval { def initialize(name) = @name = name }
    target.class_eval { def say(word) = "#{@name}: #{word}" }
    rewrap(target)
    assert_equal "ANN: hi, hi!", target.new("Ann").say("hi")
  end

  def test_a_method_of_the_class_itself
    target = Class.new { def self.say(word) = word }
    SpulProbe::Wrapping.wrap(target.singleton_class, Loud)
    target.singleton_class.class_eval do
      alias_method :say_alone, :say
      def say(word) = say_alone("#{word}, #{word}")
    end
    assert_equal "hi, hi!", target.say("hi")
  end

  def test_a_subclass_may_alias_what_it_inherits
    target = speaker
    SpulProbe::Wrapping.wrap(target, Loud)
    sub = Class.new(target) do
      alias_method :say_as_parent, :say
      def say(word) = say_as_parent(word.upcase)
    end
    assert_equal "Ann: HI!", sub.new("Ann").say("hi")
  end
end
