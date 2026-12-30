# Error codes

An error with a code says so, as in `error[no-browser]`, and
`spul explain no-browser` prints that code's page from this directory.
`spul explain` alone lists the codes. In JSON, the code is `error_code`.

Each page is `<code>.md`. It has an example that causes the error, then why it
happens and how to fix it. The example is run by the tests of `crates/spul`,
which check that it gives that code. An example that names
the daemon at `ws://127.0.0.1:7777` gets one of its own, on another port, and the
one of `no-daemon` a port where nothing listens. One that needs a browser is
skipped where there is none, except in CI. To add a code:

1. Add it to `ErrorCode` in `crates/spul-protocol/src/codes.rs`. Give one code
   to each cause that a person can fix. An assertion that fails because the app
   is wrong gets none.
2. Write its page here. Under `## Example`, a fenced block that names a file
   (such as ` ```toml spul.toml `) is written to an empty directory, and the
   `spul` commands in the `sh` block run there. The last one gives the error.
3. Set it where the error is made.

A released code is never used for another problem. One that Spul no longer
gives keeps its page, which says so.
