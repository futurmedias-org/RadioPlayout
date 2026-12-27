# Modified libraries

**English** · [Français](README.fr.md)

`skia-bindings` 0.37.0 (MIT license, <https://github.com/rust-skia/rust-skia>), as published on crates.io except for two build dependencies. Its build dependency
`thread_local = "~1.0.1"`, which it does not use, is removed. It forced the whole repository, server included, onto a version of `thread_local` affected by
GHSA-9hpw-r23r-xgm5 and an old `tracing-subscriber`. `ureq`, which downloads Skia during the build, goes from version 1 to version 3 (a few lines of
`build_support/utils.rs`): the old one brought in `webpki` 0.21, affected by GHSA-8qv2-5vq6-g2g7.

Two additions for Apple Silicon Macs, for which Skia m88 was never published prebuilt: it is compiled from its sources with a current compiler and Python 3 (this needs a
`python` command and Xcode; a few minutes, the first time), and it reuses the bindings published for Intel Macs, which `bindgen` 0.56 can no longer generate. The bindings
go to the build folder instead of `src/`.

`build_support/skia.rs` also fixes, in the downloaded Skia sources, `gn/find_xcode_sysroot.py`: under Python 3 it returns an unusable path. It likewise fixes `zutil.h`
(zlib) and `pngpriv.h` (libpng), which mistake a current macOS for Mac OS 9. Without this, the Apple Silicon build fails. Skia stays at version m88 in order to draw like
the C# studio app: see the rules between crates in `rust/README.md`.

`velopack` 1.2.158 (MIT license, <https://github.com/velopack/velopack>), as published on crates.io, without its tests, with `zip` 9 instead of 8.6 (three lines of
`src/bundle.rs` adapted): earlier versions are affected by GHSA-m665-v7pm-7grj, GHSA-q7v9-x93c-xqv3, GHSA-hjqx-j4rw-g7xv and GHSA-9hj8-73fh-9963. To be removed as soon
as a stable version of velopack uses it.
