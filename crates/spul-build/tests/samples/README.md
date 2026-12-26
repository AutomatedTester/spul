# Sample components

One product card in each framework Spul has a harness for, laid out as
Vite's own starters lay out a project. The tests of `spul-build` and
`spul-engine` copy one to a repository of its own, give it a `package.json`,
and link the packages in from this repository's `node_modules`. None is a
package here, so that Spul does not build them as projects.
