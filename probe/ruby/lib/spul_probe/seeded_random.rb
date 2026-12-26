# frozen_string_literal: true

require_relative "constants"

module SpulProbe
  # Makes the runtime's random numbers follow the world's seed: Kernel#rand,
  # Random and what shuffles or samples with it, and SecureRandom, whose
  # bytes come from Random.urandom.
  #
  # Each process draws numbers of its own, or a web server and its job
  # runner would make the same ids: they are seeded from the world's seed,
  # the service, the program the process runs, and which fork of its parent it is.
  module SeededRandom
    MAIN = Ractor.current
    # Who defines Random's initialize: a subclass may have one of its own.
    INITIALIZER = Random.instance_method(:initialize).owner

    module Bytes
      def random_bytes(count) = SeededRandom.bytes(count)
      def pseudo_bytes(count) = SeededRandom.bytes(count)
    end

    class << self
      def install(seed, service)
        @names = [seed, service, *program]
        verbose, $VERBOSE = $VERBOSE, nil
        install_random
        install_srand
        reseed
        # OpenSSL has a generator of its own, which encrypted cookies use.
        Constants.on("OpenSSL::Random") { |random| random.singleton_class.prepend(Bytes) }
      ensure
        $VERBOSE = verbose
      end

      # In the `nth` child this process forked.
      def after_fork(nth)
        @names += [nth]
        reseed
      end

      def bytes(count) = @generator.bytes(count)

      def seed = @generator.rand(1 << 128)

      private

      # The program and the first thing it is asked to do, such as rails and
      # server. Bundler runs a program in its own process.
      def program
        words = [$PROGRAM_NAME, *ARGV]
        words = words.drop(2).drop_while { |w| w.start_with?("-") } if File.basename(words[0]) =~ /\Abundler?\z/ && words[1] == "exec"
        first, *rest = words
        [first, rest.find { |w| !w.start_with?("-") }].compact.map { |w| File.basename(w) }
      end

      def reseed
        @generator = Random.new(number(*@names, "generator"))
        Random.srand(number(*@names))
      end

      # A seed as long as what it is made of.
      def number(*names) = names.map(&:to_s).join("\0").unpack1("H*").to_i(16)

      # Each is a `def`, which a Ractor may call, as it may not what a block
      # defines. In a Ractor of the application's own they stay the runtime's.
      def install_random
        Random.singleton_class.class_eval do
          alias_method :spul_real_new, :new
          alias_method :spul_real_new_seed, :new_seed
          alias_method :spul_real_urandom, :urandom

          def urandom(count)
            Ractor.current.equal?(MAIN) ? SeededRandom.bytes(count) : spul_real_urandom(count)
          end

          def new_seed
            Ractor.current.equal?(MAIN) ? SeededRandom.seed : spul_real_new_seed
          end

          def new(*args, **options, &block)
            args = [new_seed] if args.empty? && options.empty? && instance_method(:initialize).owner.equal?(INITIALIZER)
            spul_real_new(*args, **options, &block)
          end
        end
      end

      def install_srand
        [Kernel, Kernel.singleton_class, Random.singleton_class].each do |owner|
          owner.class_eval do
            alias_method :spul_real_srand, :srand

            def srand(*args)
              spul_real_srand(*(args.empty? ? [Random.new_seed] : args))
            end
          end
        end
        Kernel.send(:private, :srand, :spul_real_srand)
      end
    end
  end
end
