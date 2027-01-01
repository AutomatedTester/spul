# frozen_string_literal: true

require "minitest/autorun"
require_relative "../lib/spul_probe"

# How a statement for MySQL or MariaDB is recorded. The drivers themselves are
# tried in the conformance suite, on real servers.
class MysqlTest < Minitest::Test
  {
    "  SELECT\n  *\tFROM orders \n" => "SELECT * FROM orders",
    "SELECT 'a  b',  \"c  d\", `e  f`" => "SELECT 'a  b', \"c  d\", `e  f`",
    "SELECT 'it''s  a',  'it\\'s  b'" => "SELECT 'it''s  a', 'it\\'s  b'",
    "SELECT 'a\\\\'  ,  'b  c'" => "SELECT 'a\\\\' , 'b  c'",
    "SELECT `a\\`  ,  `b`" => "SELECT `a\\` , `b`",
    "SELECT  'never  ended" => "SELECT 'never  ended",
    "SELECT  'é'".b => "SELECT 'é'"
  }.each do |text, kept|
    define_method("test_whitespace_outside_quotes_is_one_space_in_#{text}") do
      assert_equal kept, SpulProbe::Mysql.statement(text)
    end
  end

  def test_a_long_text_and_a_quote_that_never_ends_take_no_longer
    began = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    SpulProbe::Mysql.statement("-- don't\nINSERT INTO t VALUES ('{#{'\\"a\\":  \\"b\\",' * 100_000}}')")
    SpulProbe::Mysql.statement("SELECT '#{"a\\'  " * 1_000_000}'")
    assert_operator Process.clock_gettime(Process::CLOCK_MONOTONIC) - began, :<, 5
  end
end
