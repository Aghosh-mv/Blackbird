# Bundled UI fonts — provenance and licences

Inter and IBM Plex Mono are embedded into `blackbird-ui` at compile
time (`include_bytes!` in `src/design.rs`); the two Noto icon subsets
are embedded as byte arrays in `src/icon_fonts.rs` (regenerate with
`scripts/embed_icon_fonts.py`), so their exact bytes are reviewable
in version control. No download at runtime; the GUI
works offline. All bundled fonts are SIL Open Font License 1.1
(`OFL.txt` in this directory, staged into UI alpha bundles as
`licenses/fonts/OFL.txt` with this file as `licenses/fonts/NOTICE.md`).

| File | Face | Source | Licence |
|---|---|---|---|
| `Inter-Regular.ttf` | Inter Regular (400) | Google Fonts (`fonts.gstatic.com/s/inter/v21`, OFL) | SIL Open Font License 1.1 (`OFL.txt`) |
| `Inter-Bold.ttf` | Inter Bold (700) | Google Fonts (`fonts.gstatic.com/s/inter/v21`, OFL) | SIL Open Font License 1.1 (`OFL.txt`) |
| `IBMPlexMono-Regular.ttf` | IBM Plex Mono Regular (400) | Google Fonts (`fonts.gstatic.com/s/ibmplexmono/v23`, OFL) | SIL Open Font License 1.1 (`OFL.txt`) |
| `src/icon_fonts.rs` (`NOTO_SANS_SYMBOLS2_SUBSET`) | Noto Sans Symbols 2 (subset: 21 icon glyphs + space) | Noto fonts, subsetted with `fontTools` | SIL Open Font License 1.1 (`OFL.txt`); Copyright 2017 Google Inc. |
| `src/icon_fonts.rs` (`NOTO_SANS_MATH_SUBSET`) | Noto Sans Math (subset: U+21BA, U+2295, U+2319 + space) | Noto fonts, subsetted with `fontTools` | SIL Open Font License 1.1 (`OFL.txt`); Copyright 2018 Google LLC |

Inter and Plex Mono were served as woff2 by Google Fonts and
decompressed to TTF with `fontTools` (brotli). The glyphs are
unchanged; only the container format differs. The Noto subsets are
Modified Versions under the OFL: glyphs are unchanged, the set is
reduced to the icon codepoints below, and no Reserved Font Name is
declared for either face.

## Why symbol subsets

Inter and IBM Plex Mono carry no geometric shapes (U+25xx/U+23xx), so
the icon set (`design::icons`) needs symbols faces as last-resort
fallback. Together the two Noto subsets cover all 24 icon codepoints
Inter/Plex lack; `design::tests::every_icon_codepoint_is_covered_by_a_bundled_font`
asserts coverage against the bundled cmaps so a missing glyph fails
locally instead of rendering as tofu.
