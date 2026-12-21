# HTML parser dependency review

`html5ever = "=0.35.0"` was published on 2025-07-02 and declares Rust
1.70.0. It predates 2026-11-23 and supports the crate's Rust 1.85 baseline.
cpf supplies its own tree sink and walks the DOM directly. No CSS selector
engine or companion DOM crate is used.

The implementation uses the published 0.35.0 sources of `html5ever` and
`markup5ever`: `parse_document`, `TreeSink` (including its `ElemName` GAT),
`ElementFlags`, `NodeOrText`, `QualName::expanded`, `Attribute` and the
namespace macros. `TendrilSink::one` and `StrTendril::push_tendril` were
checked against tendril 0.4.3. Input is decoded strictly (UTF-8 by default; explicit legacy opt-in below)
before passing Unicode to the parser; the parser's lossy `from_utf8`
adapter is deliberately unused.

The lockfile was resolved with `cargo update -p cpforge` to introduce the
new dependency, then `cargo update -p html5ever --precise 0.35.0`.
Existing package versions were unchanged. The added packages and their
published license declarations are:

| Package | Version | License declaration |
|---|---|---|
| futf | 0.1.5 | MIT / Apache-2.0 |
| html5ever | 0.35.0 | MIT OR Apache-2.0 |
| lock_api | 0.4.14 | MIT OR Apache-2.0 |
| mac | 0.1.1 | MIT/Apache-2.0 |
| markup5ever | 0.35.0 | MIT OR Apache-2.0 |
| match_token | 0.35.0 | MIT OR Apache-2.0 |
| new_debug_unreachable | 1.0.6 | MIT |
| parking_lot | 0.12.5 | MIT OR Apache-2.0 |
| parking_lot_core | 0.9.12 | MIT OR Apache-2.0 |
| phf | 0.11.3 | MIT |
| phf_codegen | 0.11.3 | MIT |
| phf_generator | 0.11.3 | MIT |
| phf_shared | 0.11.3 | MIT |
| precomputed-hash | 0.1.1 | MIT |
| rand | 0.8.8 | MIT OR Apache-2.0 |
| rand_core | 0.6.4 | MIT OR Apache-2.0 |
| redox_syscall | 0.5.18 | MIT |
| siphasher | 1.0.4 | MIT OR Apache-2.0 |
| string_cache | 0.8.9 | MIT OR Apache-2.0 |
| string_cache_codegen | 0.5.4 | MIT OR Apache-2.0 |
| tendril | 0.4.3 | MIT/Apache-2.0 |
| utf-8 | 0.7.6 | MIT OR Apache-2.0 |
| web_atoms | 0.1.3 | MIT OR Apache-2.0 |

The legacy slash declarations denote the same MIT/Apache dual licensing.
Both licenses are already accepted by `about.toml`. All added releases
predate 2026-11-23. Declared MSRVs are at most 1.71; the remaining packages
have no declared MSRV. Dependency resolution selected Rust 1.85-compatible
versions; compilation remains a CI check.

`Document::parse` handles charset precedence, BOM removal and whole-page
UTF-8 validation. Adapters must use it before recognition and sample
selection. `canonical_sample` operates on a selected element, preserving
empty samples and enforcing the decoded-byte cap, including an appended
LF. Missing headings, missing sample elements and sample pair counts are
adapter responsibilities. HTML5 syntax recovery itself is not a parser
failure.

The tests include every byte-table row in sites §10.6 (both empty variants),
the UTF-8/BOM and charset cases, newline/entity boundaries, DOM lookup,
tree recovery and the canonical size bound. Publication through `cpf fetch`
(SI-6.20) belongs to the later adapter/storage integration.

Only acmp opts in to strict Windows-1251 decoding through `Document::parse_legacy`;
other adapters retain the UTF-8-only path. The byte prescan, encoding label
allowlist and `parser_failure{utf8|encoding}` rules are in sites §7 step 1.

For C35, `encoding_rs = "=0.8.35"` declares `rust-version = "1.36"`, below
cpforge's MSRV 1.88. Its `(Apache-2.0 OR MIT) AND BSD-3-Clause` license
expression is satisfied by the existing `about.toml` accepted list. Its only
required dependency is the already locked `cfg-if` 1.x; no other package is
added. The published manifest and crates.io checksum were reviewed; CI
verifies compilation and licenses on the locked graph.
