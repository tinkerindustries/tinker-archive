#!/usr/bin/env bash
# Makes an app bundle for development, so that the Finder can hand it files and the menu bar has its name. It is the
# bundle of a release, made by packaging/release-macos.sh, but built as any release build is and signed only for this
# machine.
#
#   crates/gui/scripts/bundle-macos.sh [folder to make it in]
#
# The system registers the bundle by itself within seconds, before it is ever opened, and offers it under Open With for
# the types in its Info.plist. No default application changes. Its two services, "Extract here" and "Extract to
# folder", are only picked up from an Applications folder, such as ~/Applications. To undo both:
#
#   /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -u <bundle>
#   rm -rf <bundle>
#
# By default in cargo's target folder. Keep it out of the temporary folder: the system does not learn which files an
# app there opens. Prints the bundle's path.
exec "$(dirname "$0")/../../../packaging/release-macos.sh" --bundle-only "$@"
