"""How a statement for MySQL or MariaDB is recorded. The drivers themselves are
tried in the conformance suite, on real servers."""

import time

import pytest

from spul_probe._mysql import statement_of


@pytest.mark.parametrize(
    "text, kept",
    [
        ("  SELECT\n  *\tFROM orders \n", "SELECT * FROM orders"),
        (b"SELECT 'a  b',  \"c  d\", `e  f`", "SELECT 'a  b', \"c  d\", `e  f`"),
        ("SELECT 'it''s  a',  'it\\'s  b'", "SELECT 'it''s  a', 'it\\'s  b'"),
        ("SELECT 'a\\\\'  ,  'b  c'", "SELECT 'a\\\\' , 'b  c'"),
        ("SELECT `a\\`  ,  `b`", "SELECT `a\\` , `b`"),
        ("SELECT  'never  ended", "SELECT 'never  ended"),
        ("SAVEPOINT `s139_x12`", "SAVEPOINT `s_x`"),
    ],
)
def test_whitespace_outside_quotes_is_one_space(text, kept):
    assert statement_of(text) == kept


def test_a_quote_that_never_ends_takes_no_longer():
    began = time.perf_counter()
    statement_of("-- don't\nINSERT INTO t VALUES ('{%s}')" % ('\\"a\\":  \\"b\\",' * 100_000))
    assert time.perf_counter() - began < 2
