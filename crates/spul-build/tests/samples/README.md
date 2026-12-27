# Sample components

One product card in each framework Spul has a harness for, laid out as the
framework's own starter lays out a project. The tests of `spul-build` and
`spul-engine` copy one to a repository of its own, give it a `package.json`,
and link the packages in from this repository's `node_modules`.

Angular's is a project of its own, with its own lockfile. Its packages are many,
and its compiler takes an older TypeScript than the rest of this repository.
Install them with `npm ci --prefix crates/spul-build/tests/samples/angular`.
Spul finds it as a project, so it has no scripts to run where those are not
installed. The others are not packages.
