# Changelog

## 0.2.1, 31 December 2026

- For archives started from the file manager's menu, `Choose another folder…` extracts into the folder you pick. For one
  archive it closed the window and extracted nothing.
- If you cancel the folder dialog, the question about room is still there.

## 0.2.0, 31 December 2026

- Screen readers are told what is a heading, a sheet, a folder tree and the current row, and not what a sheet covers.
- Windows contrast themes. A change of theme or of the text size shows in windows that are open.
- Before several archives are extracted, the app asks if there is too little room for all of them.
- A character in a name that the usual fonts lack is drawn with any installed font that has it, or shown as `�`.
- Names in Japanese, Korean and Chinese are drawn in the form of their own language where the archive shows which it is.
- Accents on `d`, `f`, `h`, `k` and `t` sit where they should.
- Linux: files can be dragged out, and on Wayland dragged in too.
- What Slint keeps of a typed password is wiped.
- A click on an empty part of a sheet leaves the keyboard where it was.

## 0.1.0, 30 December 2026

The first version.

- Opens and extracts ZIP, tar, gzip, 7z and RAR, several threads at a time where the format allows it. It only extracts.
- `tka`, for the command line, with shell completions and a man page.
- A desktop app for Windows, macOS and Linux.
- `Extract here` and `Extract to folder` in the menus of Explorer, the Finder, Files, Dolphin, Nemo and Thunar.
- An installer and a zip for Windows, a disk image for macOS, and a deb, an AppImage and a tarball for Linux. None of
  them is signed.
