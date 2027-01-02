//! The Ruby adapter on real projects: their gems come from rubygems.org.

use std::fs::{self, File};
use std::path::Path;

use spul_build::{
    pick::{Names, Pick},
    ruby::Ruby,
    BuildAdapter,
};
use spul_protocol::protocol::{ItemOutcome, RunItem};

fn write(root: &Path, p: &str, c: &str) {
    let p = root.join(p);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, c).unwrap();
}

/// A project at `dir` whose gems go in a directory of its own, as the
/// machine's may not be writable.
fn project(root: &Path, dir: &str, gems: &str) {
    write(
        root,
        &format!("{dir}/Gemfile"),
        &format!("source \"https://rubygems.org\"\n{gems}"),
    );
    write(
        root,
        &format!("{dir}/.bundle/config"),
        "---\nBUNDLE_PATH: \"vendor/bundle\"\n",
    );
}

/// Held while Bundler may install. All of a user's Bundlers keep the list of
/// gems in one file, and on Windows none can replace it while another reads
/// it: it says that it cannot write there. A file is locked, as each test may
/// run in a process of its own.
// The toolchain that tests Spul has file locks; what Spul ships needs none.
#[allow(clippy::incompatible_msrv)]
fn installing() -> File {
    let path = concat!(env!("CARGO_TARGET_TMPDIR"), "/bundler.lock");
    let mut open = File::options();
    let one = open.create(true).truncate(false).write(true).open(path);
    let one = one.unwrap();
    one.lock().unwrap();
    one
}

/// The adapter on the projects in `root`, with their gems installed.
fn installed(root: &Path) -> Ruby {
    let ruby = Ruby::new(root);
    let names: Vec<_> = ruby.targets().unwrap().into_iter().map(|t| t.id).collect();
    let _one = installing();
    for item in ruby.build(&names).unwrap() {
        assert_eq!(item.outcome, ItemOutcome::Pass, "{item:?}");
    }
    ruby
}

fn read(items: &[RunItem]) -> Vec<(&str, ItemOutcome, &str)> {
    items
        .iter()
        .map(|i| {
            (
                i.name.as_str(),
                i.outcome,
                i.reason.as_deref().unwrap_or_default(),
            )
        })
        .collect()
}

const CART_TEST: &str = r#"
require "minitest/autorun"

class CartTest < Minitest::Test
  def test_adds = assert_equal(3, 1 + 2)

  def test_breaks = assert_equal(4, 1 + 2)

  def test_later = skip("not yet")

  def test_raises = raise(KeyError, "no price")

  def test_sees_its_hash
    File.write("hash.txt", ENV.fetch("SPUL_DEP_HASH", "none"))
  end
end

describe "a basket" do
  it "is empty at first" do
    _([]).must_be_empty
  end
end
"#;

#[test]
fn each_minitest_test_is_an_item() {
    // Minitest 6 no longer finds plugins by itself; both make reporters alike.
    for version in ["~> 5.20", "~> 6.0"] {
        for by_rake in [true, false] {
            let t = tempfile::tempdir().unwrap();
            let gems = format!("gem \"minitest\", \"{version}\"\ngem \"rake\"\n");
            project(t.path(), "cart", &gems);
            write(t.path(), "cart/test/cart_test.rb", CART_TEST);
            if by_rake {
                let rakefile = "require \"minitest/test_task\"\nMinitest::TestTask.create\n";
                write(t.path(), "cart/Rakefile", rakefile);
            }
            let ruby = installed(t.path());
            let targets = ["rb:cart".to_string()];
            let items = ruby
                .test_hashed_nodes(&[&targets], &["abc"])
                .remove(0)
                .unwrap();
            let why = format!("minitest {version}, by rake: {by_rake}");
            use ItemOutcome::*;
            assert_eq!(
                read(&items),
                [
                    ("cart::CartTest#test_adds", Pass, ""),
                    ("cart::CartTest#test_breaks", Fail, "Expected: 4 Actual: 3"),
                    ("cart::CartTest#test_later", Skipped, "not yet"),
                    ("cart::CartTest#test_raises", Fail, "KeyError: no price"),
                    ("cart::CartTest#test_sees_its_hash", Pass, ""),
                    ("cart::a basket#test_0001_is empty at first", Pass, ""),
                ],
                "{why}"
            );
            let hash = fs::read_to_string(t.path().join("cart/hash.txt")).unwrap();
            assert_eq!(hash, "abc", "{why}");
        }
    }
}

#[test]
fn each_rspec_example_is_an_item() {
    let t = tempfile::tempdir().unwrap();
    project(t.path(), "cart", "gem \"rspec\"\n");
    // The project's own choice of output stays, and hides nothing.
    write(t.path(), "cart/.rspec", "--format documentation\n");
    write(
        t.path(),
        "cart/spec/cart_spec.rb",
        r#"
RSpec.describe "Cart" do
  it("adds") { expect(1 + 2).to eq 3 }
  it("breaks") { expect(1 + 2).to eq 4 }
  it("raises") { raise KeyError, "no price" }
  xit("comes later") { }
  pending("is not done") { expect(1).to eq 2 }
  it { expect(1).to eq 1 }
end
"#,
    );
    let ruby = Ruby::new(t.path());
    // Not built first: its tests install what they need.
    let one = installing();
    let items = ruby.test(&["rb:cart".into()]).unwrap();
    drop(one);
    use ItemOutcome::*;
    assert_eq!(
        read(&items),
        [
            ("cart::Cart adds", Pass, ""),
            (
                "cart::Cart breaks",
                Fail,
                "expected: 4 got: 3 (compared using ==)"
            ),
            (
                "cart::Cart comes later",
                Skipped,
                "Temporarily skipped with xit"
            ),
            ("cart::Cart is expected to eq 1", Pass, ""),
            ("cart::Cart is not done", Skipped, "No reason given"),
            ("cart::Cart raises", Fail, "KeyError: no price"),
        ]
    );

    // What goes wrong outside an example fails the project.
    write(t.path(), "cart/spec/cart_spec.rb", "nonsense\n");
    let items = ruby.test(&["rb:cart".into()]).unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].name, "rb:cart");
    assert_eq!(items[0].outcome, Fail);
    let why = items[0].reason.as_deref().unwrap();
    assert!(why.contains("nonsense"), "{why}");
}

#[test]
fn a_build_installs_what_is_missing_and_leaves_the_hash_alone() {
    let t = tempfile::tempdir().unwrap();
    project(t.path(), "cart", "gem \"rake\"\n");
    write(t.path(), "cart/lib/cart.rb", "");
    let ruby = Ruby::new(t.path());
    let _one = installing();
    let targets = ["rb:cart".to_string()];
    let built = ruby.build(&targets).unwrap();
    assert_eq!(built[0].outcome, ItemOutcome::Pass, "{built:?}");
    let lock = t.path().join("cart/Gemfile.lock");
    let written = fs::read_to_string(&lock).unwrap();
    assert!(t.path().join("cart/vendor/bundle").is_dir());
    let before = ruby.targets().unwrap();
    ruby.build(&targets).unwrap();
    assert_eq!(ruby.targets().unwrap(), before);
    assert_eq!(fs::read_to_string(&lock).unwrap(), written);
}

#[test]
fn a_failed_install_fails_the_build_and_the_tests() {
    let t = tempfile::tempdir().unwrap();
    project(t.path(), "cart", "gem \"spul-no-such-gem-anywhere\"\n");
    write(t.path(), "cart/test/cart_test.rb", CART_TEST);
    let ruby = Ruby::new(t.path());
    let _one = installing();
    let built = ruby.build(&["rb:cart".into()]).unwrap();
    assert_eq!(built[0].outcome, ItemOutcome::Fail);
    let why = built[0].reason.as_deref().unwrap();
    assert!(why.contains("spul-no-such-gem-anywhere"), "{why}");
    // Bundler's message to its end, though it is longer than a line.
    assert!(why.ends_with("or installed locally."), "{why}");
    let tested = ruby.test(&["rb:cart".into()]).unwrap();
    assert_eq!(tested.len(), 1);
    assert_eq!(tested[0].name, "rb:cart");
    let why = tested[0].reason.as_deref().unwrap();
    assert!(why.starts_with("build failed: bundle install"), "{why}");
}

/// `bin/rails` as Rails' own answers when its database is not there yet.
const RAILS: &str = r##"
File.write("ran.txt", "#{ARGV.join(" ")} #{ENV["RAILS_ENV"]}\n", mode: "a")
case ARGV
when ["db:create"] then File.write("tmp-database", "")
when ["test:all"]
  abort "Database not found: shop_test. (ActiveRecord::NoDatabaseError)" unless File.exist?("tmp-database")
  require "minitest/autorun"
  Dir["test/**/*_test.rb"].each { |f| require File.expand_path(f) }
end
"##;

#[test]
fn a_rails_application_without_its_test_database_gets_one() {
    let t = tempfile::tempdir().unwrap();
    project(t.path(), "shop", "gem \"minitest\"\n");
    write(t.path(), "shop/config/application.rb", "");
    write(
        t.path(),
        "shop/bin/rails",
        &format!("require \"bundler/setup\"\n{RAILS}"),
    );
    write(
        t.path(),
        "shop/test/cart_test.rb",
        "class CartTest < Minitest::Test\n  def test_adds = assert_equal(2, 1 + 1)\nend\n",
    );
    let ruby = installed(t.path());
    for _ in 0..2 {
        let items = ruby.test(&["rb:shop".into()]).unwrap();
        let expected = [("shop::CartTest#test_adds", ItemOutcome::Pass, "")];
        assert_eq!(read(&items), expected);
    }
    let ran = fs::read_to_string(t.path().join("shop/ran.txt")).unwrap();
    let ran: Vec<&str> = ran.lines().collect();
    let all = "test:all test";
    assert_eq!(ran, [all, "db:create test", all, all]);
}

/// As Rails answers on Windows, where it cannot tell that the database is not
/// there, nor make its tables.
#[cfg(windows)]
#[test]
fn a_rails_application_on_windows_gets_its_tables_as_well() {
    let t = tempfile::tempdir().unwrap();
    project(t.path(), "shop", "gem \"minitest\"\n");
    write(t.path(), "shop/config/application.rb", "");
    let rails = r##"
require "bundler/setup"
File.write("ran.txt", "#{ARGV.join(" ")} #{ENV["RAILS_ENV"]}\n", mode: "a")
case ARGV
when ["db:create"] then File.write("tmp-database", "")
when ["db:test:prepare"] then File.write("tmp-tables", "")
when ["test:all"]
  closed = "server closed the connection unexpectedly (ActiveRecord::ConnectionNotEstablished)"
  abort closed unless File.exist?("tmp-database")
  unless File.exist?("tmp-tables")
    puts "Migrations are pending. To resolve this issue, run:"
    exit false
  end
  require "minitest/autorun"
  Dir["test/**/*_test.rb"].each { |f| require File.expand_path(f) }
end
"##;
    write(t.path(), "shop/bin/rails", rails);
    write(
        t.path(),
        "shop/test/cart_test.rb",
        "class CartTest < Minitest::Test\n  def test_adds = assert_equal(2, 1 + 1)\nend\n",
    );
    let items = installed(t.path()).test(&["rb:shop".into()]).unwrap();
    let expected = [("shop::CartTest#test_adds", ItemOutcome::Pass, "")];
    assert_eq!(read(&items), expected);
    let ran = fs::read_to_string(t.path().join("shop/ran.txt")).unwrap();
    let ran: Vec<&str> = ran.lines().collect();
    let all = "test:all test";
    let (create, tables) = ("db:create test", "db:test:prepare test");
    assert_eq!(ran, [all, create, all, tables, all]);
}

#[test]
fn rspec_without_its_test_database_gets_one_too() {
    let t = tempfile::tempdir().unwrap();
    project(t.path(), "shop", "gem \"rspec\"\n");
    write(t.path(), "shop/config/application.rb", "");
    write(t.path(), "shop/bin/rails", RAILS);
    // As Rails' own helper is: it asks for the database as it loads.
    write(
        t.path(),
        "shop/spec/cart_spec.rb",
        r#"
module ActiveRecord
  NoDatabaseError = Class.new(StandardError)
end
raise ActiveRecord::NoDatabaseError, "Database not found: shop_test" unless File.exist?("tmp-database")
RSpec.describe("Cart") { it("adds") { expect(1 + 1).to eq 2 } }
"#,
    );
    let ruby = installed(t.path());
    let items = ruby.test(&["rb:shop".into()]).unwrap();
    let expected = [("shop::Cart adds", ItemOutcome::Pass, "")];
    assert_eq!(read(&items), expected);

    // A database that cannot be made fails the application, and says why.
    fs::remove_file(t.path().join("shop/tmp-database")).unwrap();
    write(t.path(), "shop/bin/rails", "abort 'PG::Error: no server'\n");
    let items = ruby.test(&["rb:shop".into()]).unwrap();
    let why = "bin/rails db:create failed: exited with code 1: PG::Error: no server";
    assert_eq!(read(&items), [("rb:shop", ItemOutcome::Fail, why)]);
}

#[test]
fn a_framework_spul_cannot_read_says_how_it_went() {
    let t = tempfile::tempdir().unwrap();
    project(t.path(), "cart", "");
    let ruby = installed(t.path());
    for (code, outcome) in [(0, ItemOutcome::Pass), (3, ItemOutcome::Fail)] {
        write(
            t.path(),
            "cart/test/cart_test.rb",
            &format!("exit {code}\n"),
        );
        let items = ruby.test(&["rb:cart".into()]).unwrap();
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(
            (items[0].name.as_str(), items[0].outcome),
            ("rb:cart", outcome)
        );
    }
}

#[test]
fn tests_that_stop_half_way_fail() {
    let t = tempfile::tempdir().unwrap();
    project(t.path(), "a", "gem \"minitest\"\ngem \"rspec\"\n");
    let test = "require \"minitest/autorun\"\nclass T < Minitest::Test\n  \
                def test_a = exit!(0)\nend\n";
    write(t.path(), "a/test/a_test.rb", test);
    let ruby = installed(t.path());
    let ended = "its tests ended before all of them had run, as `exit` in one does";
    let target = ("rb:a", ItemOutcome::Fail, ended);
    assert_eq!(read(&ruby.test(&["rb:a".into()]).unwrap()), [target]);

    fs::remove_dir_all(t.path().join("a/test")).unwrap();
    let spec = "RSpec.describe(\"T\") { it(\"a\") { exit!(0) } }\n";
    write(t.path(), "a/spec/a_spec.rb", spec);
    assert_eq!(read(&ruby.test(&["rb:a".into()]).unwrap()), [target]);
    // RSpec ends its run after the example, and answers with 0.
    write(t.path(), "a/spec/a_spec.rb", &spec.replace("exit!", "exit"));
    let items = ruby.test(&["rb:a".into()]).unwrap();
    assert!(
        items.iter().any(|i| i.outcome == ItemOutcome::Fail),
        "{items:?}"
    );
}

#[test]
fn a_test_command_that_runs_no_tests_is_no_pass() {
    let t = tempfile::tempdir().unwrap();
    project(t.path(), "a", "gem \"minitest\"\ngem \"rake\"\n");
    write(t.path(), "a/Rakefile", "task(:test) { }\n");
    write(t.path(), "a/test/a_test.rb", CART_TEST);
    let items = installed(t.path()).test(&["rb:a".into()]).unwrap();
    let why = "its test command ran no tests that Spul could see";
    assert_eq!(read(&items), [("rb:a", ItemOutcome::ToolError, why)]);
}

#[test]
fn what_a_test_starts_is_not_taken_for_a_test() {
    let t = tempfile::tempdir().unwrap();
    project(t.path(), "a", "gem \"minitest\"\n");
    write(
        t.path(),
        "a/test/a_test.rb",
        r#"
require "minitest/autorun"
class OuterTest < Minitest::Test
  def test_a_runner
    inner = 'require "minitest/autorun"; class Inner < Minitest::Test; def test_x = flunk; end'
    refute system("ruby", "-e", inner, out: File::NULL)
  end

  def test_another_library_path
    seen = IO.popen({ "RUBYLIB" => "lib" }, ["ruby", "-e", "print ENV.keys.grep(/SPUL.*REPORT/)"], err: [:child, :out], &:read)
    assert_equal "[]", seen
  end
end
"#,
    );
    let items = installed(t.path()).test(&["rb:a".into()]).unwrap();
    assert_eq!(
        read(&items),
        [
            ("a::OuterTest#test_a_runner", ItemOutcome::Pass, ""),
            (
                "a::OuterTest#test_another_library_path",
                ItemOutcome::Pass,
                ""
            ),
        ]
    );
}

#[test]
fn a_syntax_error_fails_the_check() {
    let t = tempfile::tempdir().unwrap();
    write(t.path(), "a/Gemfile", "");
    write(t.path(), "a/lib/ok.rb", "def f = 1\n");
    write(t.path(), "a/tmp/bad.rb", "def f(\n");
    write(
        t.path(),
        "a/lib/generators/x/templates/x.rb",
        "class <%= name %>\nend\n",
    );
    write(t.path(), "b/Gemfile", "");
    write(t.path(), "b/lib/bad.rb", "def f(\n");
    let items = Ruby::new(t.path())
        .check_targets(&["rb:a".into(), "rb:b".into()])
        .unwrap();
    let got: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.outcome)).collect();
    assert_eq!(
        got,
        [
            ("check: ruby syntax a", ItemOutcome::Pass),
            ("check: ruby syntax b", ItemOutcome::Fail),
        ]
    );
    let why = items[1].reason.as_deref().unwrap();
    assert!(why.contains("bad.rb:"), "{why}");
}

#[test]
fn an_unknown_project_is_a_tool_error() {
    let t = tempfile::tempdir().unwrap();
    write(t.path(), "a/Gemfile", "");
    write(t.path(), "a/x.rb", "");
    let ruby = Ruby::new(t.path());
    assert!(ruby.test(&["rb:ghost".into()]).is_err());
    assert!(ruby.build(&["npm:a".into()]).is_err());
}

/// The names of the items of a run of the tests `pick` is for.
fn picked(ruby: &Ruby, root: &Path, files: &[&str], names: Names) -> Vec<String> {
    let files = files.iter().map(|f| root.join(f)).collect();
    let pick = Pick {
        files,
        names,
        ..Default::default()
    };
    let items = ruby.test_picked(&["rb:cart".into()], "abc", &pick).unwrap();
    items.into_iter().map(|i| i.name).collect()
}

#[test]
fn minitest_runs_the_picked_tests_only() {
    for version in ["~> 5.20", "~> 6.0"] {
        for by_rake in [true, false] {
            let t = tempfile::tempdir().unwrap();
            let gems = format!("gem \"minitest\", \"{version}\"\ngem \"rake\"\n");
            project(t.path(), "cart", &gems);
            write(t.path(), "cart/test/cart_test.rb", CART_TEST);
            let more = "require \"minitest/autorun\"\nclass MoreTest < Minitest::Test\n  \
                        def test_adds = File.write(\"more.txt\", \"\")\nend\n";
            write(t.path(), "cart/test/more_test.rb", more);
            if by_rake {
                let rakefile = "require \"rake/testtask\"\nRake::TestTask.new do |t|\n  \
                                t.pattern = \"test/**/*_test.rb\"\nend\n";
                // Minitest has a task of its own, which takes no TEST.
                let own = "require \"minitest/test_task\"\nMinitest::TestTask.create\n";
                let rakefile = if version == "~> 6.0" { own } else { rakefile };
                write(t.path(), "cart/Rakefile", rakefile);
            }
            let ruby = installed(t.path());
            let of = |files: &[&str], names| picked(&ruby, t.path(), files, names);
            let containing = |name: &str| Names::Containing(name.into());
            let adds = "cart::CartTest#test_adds";
            assert_eq!(of(&[], containing(adds)), [adds]);
            assert_eq!(
                of(&["cart/test/cart_test.rb"], containing("test adds")),
                [adds]
            );
            assert!(!t.path().join("cart/more.txt").exists());
            let more = "cart::MoreTest#test_adds";
            assert_eq!(of(&["cart/test/more_test.rb"], Names::Any), [more]);
            assert_eq!(of(&[], containing("is empty")).len(), 1);
            assert_eq!(of(&[], containing("gone")), [""; 0]);
        }
    }
}

#[test]
fn a_picked_run_that_fails_outside_its_tests_fails() {
    let t = tempfile::tempdir().unwrap();
    project(t.path(), "cart", "gem \"minitest\", \"~> 5.20\"\n");
    let ruby = installed(t.path());
    let adds = "cart::CartTest#test_adds";
    let of = |said: &str| {
        let ends = format!("{CART_TEST}\nMinitest.after_run {{ warn \"{said}\"; exit! 1 }}\n");
        write(t.path(), "cart/test/cart_test.rb", &ends);
        picked(&ruby, t.path(), &[], Names::Containing(adds.into()))
    };
    assert_eq!(of("a thread was left"), [adds, "rb:cart"]);
    // That is of all the tests.
    let covers = "Line coverage (9.00%) is below the expected minimum coverage (90.00%).";
    assert_eq!(of(covers), [adds]);
}

#[test]
fn rspec_runs_the_picked_examples_only() {
    let t = tempfile::tempdir().unwrap();
    project(t.path(), "cart", "gem \"rspec\"\n");
    let spec = |name: &str| {
        format!("RSpec.describe \"{name}\" do\n  it(\"adds\") {{ }}\n  it(\"pays\") {{ }}\nend\n")
    };
    write(t.path(), "cart/spec/cart_spec.rb", &spec("Cart"));
    write(t.path(), "cart/spec/till_spec.rb", &spec("Till"));
    let ruby = installed(t.path());
    let of = |files: &[&str], names| picked(&ruby, t.path(), files, names);
    let till = ["cart::Till adds", "cart::Till pays"];
    assert_eq!(of(&["cart/spec/till_spec.rb"], Names::Any), till);
    assert_eq!(
        of(&[], Names::Containing("adds".into())),
        ["cart::Cart adds", till[0]]
    );
    assert_eq!(of(&[], Names::Exactly(vec![till[1].into()])), till[1..]);
}
