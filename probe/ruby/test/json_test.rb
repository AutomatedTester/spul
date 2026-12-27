# frozen_string_literal: true

require "json"
require "minitest/autorun"
require_relative "../lib/spul_probe/json"

class JsonTest < Minitest::Test
  Json = SpulProbe::Json

  def test_writes_what_the_json_library_reads_back
    value = {
      "text" => "café “£” \u{1F375} \"\\/\n\t\u0001", "list" => [1, -2, 1.5, true, false, nil, [], {}],
      "time" => 946_684_800_123.25
    }
    assert_equal value, JSON.parse(Json.generate(value))
    assert_equal '{"a":946684800000}', Json.generate(a: 946_684_800_000.0)
  end

  def test_writes_bytes_that_are_not_text
    assert_equal "/caf\u{FFFD}", JSON.parse(Json.generate("/caf\xE9"))
    assert_equal "/café", JSON.parse(Json.generate("/café".b))
    assert_equal "/café", JSON.parse(Json.generate("/café".encode(Encoding::ISO_8859_1)))
  end

  def test_refuses_what_has_no_json_form
    assert_raises(ArgumentError) { Json.generate(Float::NAN) }
    assert_raises(ArgumentError) { Json.generate(Object.new) }
  end

  def test_reads_what_the_json_library_writes
    value = { "a" => [1, -2.5, 1e30, "x\"\\\n\u0001£", true, false, nil, {}, []], "b" => { "c" => "" } }
    assert_equal value, Json.parse(JSON.pretty_generate(value))
    assert_equal value, Json.parse(JSON.generate(value, ascii_only: true))
    assert_equal "\u{1F375}/", Json.parse('"\ud83c\udf75\/"')
  end

  def test_refuses_what_is_not_json
    ["", "{", '{"a"}', "[1,]", '"', '"\x"', '"\ud83c"', "01", "nul", "1 2", "{a:1}"].each do |text|
      assert_raises(Json::ParseError, text) { Json.parse(text) }
    end
  end
end
