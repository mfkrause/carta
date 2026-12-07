# Vendored Djot syntax specification

`spec.md` is the [Djot syntax reference](https://djot.net/), taken verbatim from `doc/syntax.md` of
the [`jgm/djot`](https://github.com/jgm/djot) repository at the commit recorded in `VERSION`. It is
authored by John MacFarlane and contributors and released under the MIT license (see `LICENSE`).

It is vendored here as a public format specification, an allowed source of truth for this
clean-room implementation of the Djot reader and writer. Where the specification and the pinned
pandoc binary disagree, the conformance suite decides parity, and a defect in pandoc is recorded as
a control instead.

To refresh or re-pin: fetch `doc/syntax.md` and `LICENSE` from the repository at the new commit,
replace `spec.md` and `LICENSE`, and record the commit in `VERSION`.
