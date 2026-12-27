# frozen_string_literal: true

module SpulProbe
  # Just enough JSON for the probe's messages: the json library is a default
  # gem, which the probe must not load (see spul_probe.rb).
  module Json
    class ParseError < StandardError; end

    ESCAPES = {
      '"' => '\"', "\\" => "\\\\", "\n" => '\n', "\r" => '\r', "\t" => '\t',
    }.freeze
    UNESCAPES = {
      '"' => '"', "\\" => "\\", "/" => "/", "b" => "\b", "f" => "\f",
      "n" => "\n", "r" => "\r", "t" => "\t",
    }.freeze
    NUMBER = /\G-?(?:0|[1-9]\d*)(\.\d+)?([eE][-+]?\d+)?/
    LITERALS = { "true" => true, "false" => false, "null" => nil }.freeze

    module_function

    def generate(value)
      case value
      when Hash
        "{#{value.map { |k, v| "#{string(k.to_s)}:#{generate(v)}" }.join(",")}}"
      when Array then "[#{value.map { |v| generate(v) }.join(",")}]"
      when String, Symbol then string(value.to_s)
      when Float
        raise ArgumentError, "#{value} has no JSON form" unless value.finite?

        value == value.to_i ? value.to_i.to_s : value.to_s
      when Integer, true, false then value.to_s
      when nil then "null"
      else raise ArgumentError, "#{value.class} has no JSON form"
      end
    end

    # Bytes that are not text, such as those of a path, become U+FFFD.
    def string(text)
      text = text.b.force_encoding(Encoding::UTF_8) if text.encoding == Encoding::BINARY
      text = text.encode(Encoding::UTF_8, invalid: :replace, undef: :replace).scrub("\u{FFFD}")
      escaped = text.gsub(/["\\\u0000-\u001f]/) { |c| ESCAPES[c] || format('\u%04x', c.ord) }
      "\"#{escaped}\""
    end

    def parse(text)
      Parser.new(text).parse
    end

    # A recursive descent parser over one message.
    class Parser
      def initialize(text)
        @text = text
        @at = 0
      end

      def parse
        value = value()
        space
        fail_at("the end") unless @at == @text.length
        value
      end

      private

      def fail_at(expected)
        raise ParseError, "expected #{expected} at #{@at}"
      end

      def space
        @at += 1 while @text[@at]&.match?(/[ \t\r\n]/)
      end

      def take?(char)
        space
        return false unless @text[@at] == char

        @at += 1
        true
      end

      def take(char)
        take?(char) || fail_at(char)
      end

      def value
        space
        case @text[@at]
        when "{" then object
        when "[" then array
        when '"' then string
        when "t", "f", "n" then literal
        else number
        end
      end

      def object
        take("{")
        out = {}
        return out if take?("}")

        loop do
          space
          key = string
          take(":")
          out[key] = value
          break unless take?(",")
        end
        take("}")
        out
      end

      def array
        take("[")
        out = []
        return out if take?("]")

        loop do
          out << value
          break unless take?(",")
        end
        take("]")
        out
      end

      def literal
        word = @text.match(/\G(?:true|false|null)/, @at) or fail_at("a value")
        @at = word.end(0)
        LITERALS[word[0]]
      end

      def number
        found = @text.match(NUMBER, @at) or fail_at("a value")
        @at = found.end(0)
        found[1] || found[2] ? found[0].to_f : found[0].to_i
      end

      def string
        fail_at("a string") unless @text[@at] == '"'
        @at += 1
        out = +""
        loop do
          plain = @text.match(/\G[^"\\]*/, @at)
          out << plain[0]
          @at = plain.end(0)
          case @text[@at]
          when '"'
            @at += 1
            return out
          when "\\" then out << escape
          else fail_at("the end of a string")
          end
        end
      end

      def escape
        code = @text[@at + 1]
        if code == "u"
          first = hex
          return [first].pack("U") unless (0xD800..0xDBFF).cover?(first)

          fail_at("a low surrogate") unless @text[@at, 2] == '\u'
          second = hex
          fail_at("a low surrogate") unless (0xDC00..0xDFFF).cover?(second)
          return [0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)].pack("U")
        end
        @at += 2
        UNESCAPES[code] || fail_at("an escape")
      end

      def hex
        digits = @text.match(/\G\\u(\h{4})/, @at) or fail_at("four hex digits")
        @at = digits.end(0)
        digits[1].hex
      end
    end
  end
end
