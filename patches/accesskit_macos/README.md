# AccessKit macOS adapter

This is the macOS adapter for [AccessKit](https://accesskit.dev/). It exposes an AccessKit accessibility tree through the Cocoa `NSAccessibility` protocol.

## Known issues

- The selected state of ListBox items is not reported ([#520](https://github.com/AccessKit/accesskit/issues/520))

## Clipper's copy

Version 0.26.3 from crates.io (MIT or Apache-2.0) with one change, in `SubclassingAdapter`'s `drop`
(`src/subclass.rs`): closing a window ended the app when AppKit was observing its view. Drop this
copy, and `[patch.crates-io]` in `Cargo.toml`, once a release has the fix.
