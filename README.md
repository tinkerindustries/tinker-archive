# tinker-archive

A very fast archive extractor for Windows, macOS and Linux, with a command line and a desktop app.

It opens **ZIP, tar, gzip, 7z and RAR**. It only extracts: it does not create archives.

> Early development. See [docs/PLAN.md](docs/PLAN.md) for what is built and what is next.

## The desktop app

    cargo build --release -p tinker-archive-gui

It needs Rust 1.95, and on Linux `pkg-config` and `libfontconfig-dev`. The program is `tinker-archive`. On macOS,
`crates/gui/scripts/bundle-macos.sh` makes an app bundle for development, so that the Finder can hand it files.

On Windows and Linux, the app's Settings can add `Extract here` and `Extract to folder` to the file manager's menu, and
offer the app for opening archives. All are off until you turn them on. On macOS the two commands are under `Services`
in the Finder's menu, once the app is bundled. Installers and downloads are not built yet.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)

The app's interface is built with [Slint](https://slint.dev), under its Royalty-free licence.

### Known gaps in the first version

- Screen readers: there are no roles for headings, dialogs or the folder tree, and what is behind an open sheet can
  still be reached in browse mode. No screen reader has been tried.
- There is no Windows high-contrast theme.
- A typed password is held in a string of Slint's, which is freed but not wiped. The app empties the field when the
  sheet closes, and wipes its own copy.
- Before several archives are extracted at once there is no question about low space, only before one.
- Windows' text size is read when the app starts: a change takes effect at the next start.
- Some symbols and rare scripts in names can be drawn as blanks, where no font that was chosen has them. Mathematical
  and circled letters, which would be among them, are shown as ordinary letters, and the row says that the name has
  unusual characters. What is extracted has the name as it is.
- Linux: files cannot be dragged out, and can be dragged in only under X11.
- Characters that the app's own font lacks are drawn with a font that Slint picks without knowing the language: the
  Japanese comma can appear in its Chinese form, and a few accented letters have the accent too high.

## Licence

tinker-archive's own code is MIT: see [LICENSE](LICENSE).

**Reading RAR uses the official UnRAR source, which is not MIT.** It is in [`crates/unrar`](crates/unrar) under
[its own licence](crates/unrar/LICENSE.md), which among other things forbids using it to build a RAR compressor. A binary
built with RAR support, which is the default, is distributed under both, and that file goes with it.

To build without it, so that everything is MIT-compatible and RAR files are reported as unsupported:

    cargo build --release -p tinker-archive-cli --no-default-features

Building with RAR needs a C++ compiler: Visual Studio's build tools, Xcode's command line tools, or g++.
