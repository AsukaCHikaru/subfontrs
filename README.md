# subfontrs

Subsets the web fonts of static pages to the characters each page uses.

A Rust port of the parts of [subfont](https://github.com/Munter/subfont) 7.2.1 that
[one site](https://github.com/AsukaCHikaru/portfolio) uses, with byte for byte
identical output. It is **not** a drop-in replacement: see [limits](#limits).

## Usage

```sh
bun add -d @asukawang/subfontrs
subfontrs <root> <page.html>...
```

Works like `subfont <page> --in-place --root <root>` run for each page in turn:

1. Finds out which characters each page renders in which `@font-face`.
2. Writes the subsets to `<root>/subfont/fonts-<hash>.css`.
3. Moves the full fonts to `<root>/subfont/fallback-<hash>.css`, loaded lazily.
4. Edits the pages, and the `font-family` values in their stylesheets, in place.

Run it once per build, on fresh output. There are binaries for macOS (arm64) and
Linux (x64, glibc).

## Limits

- Every page has to link the same stylesheets, by root-relative url.
- One of those stylesheets has all the `@font-face` rules.
- No `<style>` elements, and no `media` attributes on stylesheet links.
- Subsets are always WOFF2, with `font-display: swap`.
- CSS it can't trace, such as `var()` in `font-family` or counters, is an error.

## Development

`cargo test --release` needs a Rust toolchain and a C++ compiler. It compares the
output for `tests/fixture/input` with what subfont made of it.

Subsetting and WOFF2 compression decide the bytes of the output, so `vendor/` has
the exact revisions behind subfont's wasm builds, reduced to what gets compiled:

| Library  | Revision                                   | Via              |
| -------- | ------------------------------------------ | ---------------- |
| harfbuzz | `2c4bc83244ff31bd30dde3c18b71a3a70d3533d0` | harfbuzzjs 0.4.7 |
| woff2    | `a0d0ed7da27b708c0a4e96ad7a998bddc933c06e` | wawoff2 2.0.1    |
| brotli   | `533843e3546cd24c8344eaa899c6b0b681c8d222` | woff2 submodule  |

### Releasing

Bump the version in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, and
publish a GitHub release tagged `v<version>`. CI publishes the packages through npm
trusted publishing, which has to be set up for each of the three packages.

Trusted publishing only works for packages that exist, so the first version has to
be published by hand, from the `npm-packages` artifact of a CI run.

## AI disclosure

The code, tests and documentation in this repository were written by an AI coding
agent (Claude Code), directed by the maintainer. The vendored libraries in `vendor/`
are unmodified third-party code. Correctness is checked by comparing the output with
that of the original subfont, byte for byte.

## License

MIT. See [THIRD_PARTY_LICENSES](THIRD_PARTY_LICENSES) for the code it is based on
and includes. The fonts in `tests/fixture` are subsets of Noto Sans and Noto Serif
JP, under the [SIL Open Font License 1.1](https://openfontlicense.org).
