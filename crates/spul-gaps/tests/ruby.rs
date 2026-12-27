//! Corrupted Ruby methods, run by Ruby itself.

use std::{io::Write, process::Command};

use spul_gaps::{
    corrupt::{functions, Found, Function, Language},
    is_test,
};

fn found(source: &str, lines: &[(usize, usize)]) -> Found {
    functions(Language::Ruby, source, lines).expect("it parses")
}

/// Every method a change to all of `source` corrupts.
fn all(source: &str) -> Vec<Function> {
    found(source, &[(1, usize::MAX)]).functions
}

fn names(source: &str, lines: &[(usize, usize)]) -> Vec<String> {
    let functions = found(source, lines).functions;
    functions.into_iter().map(|f| f.name).collect()
}

/// What Ruby prints when it runs each of `codes`, one line for each.
fn ruby(codes: &[String]) -> Vec<String> {
    let mut all = String::new();
    for code in codes {
        all += &format!("eval(<<'CODE', TOPLEVEL_BINDING.dup)\n{code}\nCODE\n");
    }
    let program = std::env::var("SPUL_RUBY").unwrap_or("ruby".into());
    // From a file: given as an argument, it never ended on Windows, where
    // Ruby itself expands the braces and stars of its arguments.
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(all.as_bytes()).unwrap();
    let out = Command::new(program)
        .args(["-rbigdecimal", "-rset"])
        .arg(file.path())
        .output()
        .expect("ruby");
    assert!(out.status.success(), "{out:?}\n{all}");
    let printed = String::from_utf8(out.stdout).unwrap();
    printed.lines().map(str::to_owned).collect()
}

/// What `print` is once the first method in `source` is corrupted.
fn wrong(source: &str, print: &str) -> String {
    let f = &all(source)[0];
    ruby(&[format!("{}\nputs(({print}).inspect)", f.corrupted)]).remove(0)
}

#[test]
fn what_a_method_returns_is_wrong_but_of_the_same_shape() {
    let cases = [
        ("1", "-1"),
        ("0", "1"),
        ("1.5", "-1.5"),
        ("Float::NAN", "0"),
        ("Rational(1, 2)", "(-1/2)"),
        ("BigDecimal('1')", "-0.1e1"),
        ("true", "false"),
        ("nil", "\"~\""),
        ("'ab'", "\"ba~\""),
        (":ab", ":\"ba~\""),
        ("[1, 'a']", "[-1, \"a~\"]"),
        ("[]", "[\"~\"]"),
        ("Object.new", "nil"),
        ("{ 'a' => { 'b' => 1 } } == { 'a' => 1 }", "true"),
        ("[].tap { |a| a << 1 << a }", "[-1, [...]]"),
    ];
    let method = &all("def f(v)\n  v\nend\n")[0].corrupted;
    let codes: Vec<String> = cases
        .iter()
        .map(|(value, _)| format!("{method}\nputs f({value}).inspect"))
        .collect();
    for ((value, wrong), got) in cases.iter().zip(ruby(&codes)) {
        assert_eq!(&got, wrong, "{value}");
    }
    assert_eq!(
        wrong("def f = { a: { b: 1 } }", "f == { a: { b: -1 } }"),
        "true"
    );
    assert_eq!(wrong("def f = Set[1]", "f == Set[-1]"), "true");
}

#[test]
fn the_last_value_of_each_branch_is_returned_too() {
    let source = "\
def f(n)
  return 1, 2 if n == 0 # early
  if n == 1
    n
  elsif n == 2 then n
  else
    case n
    when 3 then n
    else
      begin
        raise 'no' if n == 4
        n
      rescue RuntimeError
        9
      ensure
        n
      end
    end
  end
end
";
    let got = wrong(source, "(0..5).map { |n| f(n) }");
    assert_eq!(got, "[[-1, -2], -1, -2, -3, -9, -5]");
    let unless = "def f(n)\n  unless n\n    1\n  else\n    2\n  end\nend";
    assert_eq!(wrong(unless, "[f(nil), f(1)]"), "[-1, -2]");
    let matches = "def f(n)\n  case n\n  in Integer => m then m\n  else 7\n  end\nend";
    assert_eq!(wrong(matches, "[f(2), f('')]"), "[-2, -7]");
    let rescued = "def f(n)\n  Integer(n)\nrescue ArgumentError\n  5\nend";
    assert_eq!(wrong(rescued, "[f('2'), f('x')]"), "[-2, -5]");
}

#[test]
fn a_method_can_be_written_in_every_way_ruby_has() {
    for (source, print, value) in [
        ("def f = 1 + 1", "f", "-2"),
        ("def f() 1 end", "f", "-1"),
        ("def self.f\n  1\nend", "f", "-1"),
        ("def f\n  yield 1\nend", "f { |x| x }", "-1"),
        ("def f\n  return :a => 1\nend", "f == { a: -1 }", "true"),
        ("def f(*a)\n  return *a\nend", "f(1, 2)", "[-1, -2]"),
        (
            "def f(a)\n  a.map do |x|\n    x + 1\n  end\nend",
            "f([1])",
            "[-2]",
        ),
        (
            "def f(a)\n  a.each { |x| return x if x > 1 }\nend",
            "f([1, 2])",
            "-2",
        ),
        ("def f\n  format \"%d\", 1\nend", "f", "\"1~\""),
        ("def f\n  <<~TEXT\n    ab\n  TEXT\nend", "f", "\"\\nba~\""),
        (
            "def f\n  puts_not(<<~TEXT)\n    ab\n  TEXT\nend\ndef puts_not(x) = x",
            "f",
            "\"\\nba~\"",
        ),
        ("def f\n  x = 1\n  # done\nend", "f", "-1"),
        ("def f(a)\n  a and 1\nend", "f(2)", "-1"),
        // Its `fail` is not the word that raises.
        (
            "def f(job)\n  job.fail(1)\nend\ndef (O = Object.new).fail(x) = x",
            "f(O)",
            "-1",
        ),
        (
            "def f(a)\n  a.map { |x| return [0] if x.nil?; x + 1 }\nend",
            "[f([1]), f([nil])]",
            "[[-2], [1]]",
        ),
        (
            "def f(x)\n  x || (return 4)\nend",
            "[f(1), f(nil)]",
            "[-1, -4]",
        ),
        // What a lambda in it returns is not what it returns.
        (
            "def f\n  l = lambda { |x| return x + 1 }\n  l.(3) * 2\nend",
            "f",
            "-8",
        ),
        // Whether it is true is all that is asked.
        ("def f?(s)\n  s =~ /b/\nend", "f?('ab')", "false"),
        (
            "def f = 'a'.encode('UTF-16LE')",
            "f.encode('UTF-8')",
            "\"a~\"",
        ),
        (
            "module M\n  class Set; end\n  def self.f = [::Set.new, Set.new]\nend",
            "M.f == [::Set['~'], nil]",
            "true",
        ),
    ] {
        let f = &all(source)[0];
        let print = format!("puts(({print}).inspect)");
        let ran = ruby(&[&f.corrupted, &f.same, source].map(|code| format!("{code}\n{print}")));
        assert_eq!(ran[0], value, "{source}");
        assert_eq!(ran[1], ran[2], "{source}");
        // Whatever it is given, and with nothing done first.
        let silent = f.silent.as_ref().unwrap();
        for nothing in [&silent.after_all, &silent.at_once[0]] {
            assert_eq!(all(nothing).len(), all(source).len(), "{nothing}");
        }
    }
}

#[test]
fn a_method_that_does_nothing_does_not_tidy_up_either() {
    let source = "\
def f
  $said << 1
  2
ensure
  $said << 3 # always
end
";
    let run =
        |code: &str| ruby(&[format!("$said = []\n{code}\nputs [f, $said].inspect")]).remove(0);
    let f = &all(source)[0];
    assert_eq!(run(&f.same), "[2, [1, 3]]");
    assert_eq!(run(&f.corrupted), "[-2, [1, 3]]");
    let silent = f.silent.as_ref().unwrap();
    assert_eq!(run(&silent.after_all), "[nil, [1, 3]]");
    assert_eq!(run(&silent.at_once[0]), "[nil, []]");
}

#[test]
fn a_method_that_is_one_expression_and_gives_nothing_can_do_nothing() {
    let source = "class A\n  def f = raise(NotImplementedError)\n  def g = 1\nend";
    let f = &all(source)[0];
    assert!(!f.returns);
    let print = "puts((A.new.f rescue 1).inspect)\nputs A.new.g";
    let codes = [&f.corrupted, &f.same].map(|code| {
        // NotImplementedError is not a StandardError.
        format!(
            "{code}\n{}",
            print
                .replace(" rescue 1", "")
                .replace("A.new.f", "begin; A.new.f; rescue ScriptError; 1; end")
        )
    });
    assert_eq!(ruby(&codes), ["nil", "1", "1", "1"]);
}

#[test]
fn a_lambda_or_a_block_that_makes_a_method_is_one() {
    for source in [
        "def self.scope(name, body) = define_singleton_method(name, &body)\nscope :f, ->(x) { $a << 1; next 9 if x; 2 }",
        "def self.scope(name, body) = define_singleton_method(name, &body)\nscope :f, lambda { |x| $a << 1; return 9 if x; 2 }",
        "define_singleton_method(:f) do |x|\n  $a << 1\n  next 9 if x\n  2\nend",
    ] {
        let found = all(source);
        let f = found.iter().find(|f| f.name == "f").expect(source);
        let print = "$a = []; puts [f(true), f(nil), $a].inspect";
        let silent = f.silent.as_ref().unwrap();
        let codes = [&f.same, &f.corrupted, &silent.after_all, &silent.at_once[0]]
            .map(|code| format!("{code}\n{print}"));
        assert_eq!(
            ruby(&codes),
            ["[9, 2, [1, 1]]", "[-9, -2, [1, 1]]", "[nil, nil, [1, 1]]", "[nil, nil, []]"],
            "{source}"
        );
    }
}

#[test]
fn a_line_the_grammar_does_not_know_hides_no_other_method() {
    let source = "def f = puts 'x'\n\ndef g\n  1\nend\n";
    assert_eq!(names(source, &[(3, 5)]), ["g"]);
    let found = found(source, &[(1, 1)]);
    assert_eq!((found.functions.len(), found.outside), (0, Some(1)));
}

#[test]
fn a_method_can_give_nothing_or_stay_the_same_too() {
    let source = "\
def f(x)
  $said = x
  return 1 if x == 1
  2
end
";
    let f = &all(source)[0];
    let silent = f.silent.as_ref().expect("it returns something");
    let print = "$said = 0; puts [f(1), f(2), $said].inspect";
    let codes = [&f.same, &silent.after_all, &silent.at_once[0]].map(|c| format!("{c}\n{print}"));
    assert_eq!(
        ruby(&codes),
        ["[1, 2, 2]", "[nil, nil, 2]", "[nil, nil, 0]"]
    );
    assert!(silent.whole);
    // Every line keeps its number.
    assert_eq!(f.corrupted.lines().count(), source.lines().count());
}

#[test]
fn a_method_that_only_raises_or_loops_does_nothing() {
    let loops = &all("def f\n  $a << 1 while $a.size < 3\nend")[0];
    assert!(!loops.returns);
    let run = |code: &str| ruby(&[format!("{code}\n$a = []; f; puts $a.size")]).remove(0);
    assert_eq!(run(&loops.corrupted), "0");
    assert_eq!(run(&loops.same), "3");
    let raises = "def f\n  raise NotImplementedError\nend";
    assert_eq!(wrong(raises, "f"), "nil");
    assert!(all("def f\nend").is_empty());
}

#[test]
fn only_what_changed_of_a_method_is_wrong() {
    let source = "\
def f(n)
  if n
    1
  else
    2
  end
end
";
    let f = &found(source, &[(5, 5)]).functions[0];
    assert_eq!(f.line, 5);
    let print = "puts [f(true), f(nil)].inspect";
    assert_eq!(ruby(&[format!("{}\n{print}", f.corrupted)]), ["[1, -2]"]);
    let silent = f.silent.as_ref().unwrap();
    assert!(!silent.whole);
    let nothing = format!("{}\n{print}", silent.at_once[0]);
    assert_eq!(ruby(&[nothing]), ["[1, nil]"]);
    // The condition is part of all of it.
    assert_eq!(found(source, &[(2, 2)]).functions[0].line, 1);
}

const MODEL: &str = "\
require \"json\"

# A cart.
module Shop
  class Cart < Record
    has_many :items

    scope :open, -> { where(paid: false) }
    attr_reader :total

    def initialize(total)
      @total = total
    end

    def self.find(id) = id

    class << self
      def all
        [1]
      end
    end

    private

    def items_total
      1
    end
  end
end
";

#[test]
fn methods_are_named_after_their_class_and_scopes_are_methods() {
    assert_eq!(
        names(MODEL, &[(1, usize::MAX)]),
        ["Cart.open", "Cart.find", "Cart.all", "Cart.items_total"]
    );
    assert_eq!(names("class A::B\n  def c = 1\nend", &[(2, 2)]), ["A::B.c"]);
    // Where a line went from.
    assert_eq!(names(MODEL, &[(26, 25)]), ["Cart.items_total"]);
}

#[test]
fn code_that_runs_outside_methods_is_told_from_what_only_declares() {
    let outside = |lines| found(MODEL, &[lines]).outside;
    for declares in [(1, 5), (14, 20), (22, 28)] {
        assert_eq!(outside(declares), None, "{declares:?}");
    }
    assert_eq!(outside((6, 6)), Some(6));
    assert_eq!(outside((9, 9)), Some(9));
    // An object cannot be made without it.
    assert_eq!(outside((12, 12)), Some(12));
    assert_eq!(outside((8, 8)), None);
    let outside = |source: &str| found(source, &[(1, 1)]).outside;
    assert_eq!(outside("private :a, :b"), None);
    assert_eq!(outside("private attr_accessor :a"), Some(1));
}

#[test]
fn a_file_is_ruby_by_its_name_and_a_test_by_where_tests_are_kept() {
    for path in ["app/models/cart.rb", "lib/tasks/shop.rake"] {
        assert_eq!(Language::of(path), Some(Language::Ruby), "{path}");
        assert!(!is_test(path), "{path}");
    }
    for path in [
        "spec/models/cart_spec.rb",
        "spec/rails_helper.rb",
        "lib/cart_spec.rb",
        "test/models/cart_test.rb",
    ] {
        assert!(is_test(path), "{path}");
    }
    // Other languages keep code under these names.
    for path in ["openapi/spec/parser.py", "src/job_spec.ts", "lib/spec.rb"] {
        assert!(!is_test(path), "{path}");
    }
}
