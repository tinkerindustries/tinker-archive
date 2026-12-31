import type { ReactNode } from "react"

import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { CHECKSUMS, systems, type System } from "@/release"

const CHECK_COMMAND: Record<System, string> = {
  windows: "certutil -hashfile FILE SHA256",
  macos: "shasum -a 256 FILE",
  linux: "sha256sum FILE",
}

const STEPS: Record<System, ReactNode> = {
  windows: (
    <>
      <ol>
        <li>Open the file you downloaded.</li>
        <li>
          When the warning appears, choose <b>More info</b>.
        </li>
        <li>
          Choose <b>Run anyway</b>.
        </li>
      </ol>
      <p>
        If Smart App Control is on, Windows blocks the app and offers no way
        round it. Please don’t turn Smart App Control off for this.
      </p>
    </>
  ),
  macos: (
    <>
      <p>On macOS 15 or later:</p>
      <ol>
        <li>
          Open the app once and choose <b>Done</b>.
        </li>
        <li>
          Open <b>System Settings</b>, then <b>Privacy &amp; Security</b>.
        </li>
        <li>
          Scroll down and choose <b>Open Anyway</b>.
        </li>
      </ol>
      <p>
        The app needs macOS 11 or later and a Mac with Apple silicon. It doesn’t
        run on Intel Macs.
      </p>
    </>
  ),
  linux: (
    <>
      <p>
        The <b>.deb</b> is for Ubuntu 22.04, Debian 12, or later. It brings in
        what it needs.
      </p>
      <p>
        The <b>AppImage</b> and the <b>tar.gz</b> are for other Linux systems
        with glibc 2.35 or later. They use your system’s{" "}
        <code>libfontconfig1</code> and its X11 or Wayland libraries, which a
        desktop usually has.
      </p>
      <p>
        The AppImage also needs FUSE (<code>fusermount3</code>). Without it,
        start the app with <code>--appimage-extract-and-run</code>.
      </p>
    </>
  ),
}

export function FirstOpenDialog({
  system,
  children,
}: {
  system: System
  children: ReactNode
}) {
  return (
    <Dialog>
      <DialogTrigger className="link">{children}</DialogTrigger>
      <DialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto p-6 sm:max-w-lg">
        <DialogHeader>
          <DialogTitle className="pr-8 text-xl leading-tight font-semibold sm:text-2xl">
            Opening it the first time
          </DialogTitle>
          <DialogDescription className="text-base">
            These downloads aren’t signed yet. Windows and macOS warn you about
            apps like that. Here is how to open this one.
          </DialogDescription>
        </DialogHeader>
        <Tabs defaultValue={system} className="gap-4">
          <TabsList className="w-full group-data-horizontal/tabs:h-11">
            {systems.map(({ id, name }) => (
              <TabsTrigger key={id} value={id} className="text-base">
                {name}
              </TabsTrigger>
            ))}
          </TabsList>
          {systems.map(({ id }) => (
            <TabsContent key={id} value={id} className="steps text-base">
              {STEPS[id]}
              <p className="border-t pt-3 text-muted-foreground">
                To check the file, run
                <code className="block text-[0.85em]">{CHECK_COMMAND[id]}</code>
                and compare the answer with{" "}
                <a className="link" href={CHECKSUMS}>
                  SHA256SUMS
                </a>
                .
              </p>
            </TabsContent>
          ))}
        </Tabs>
      </DialogContent>
    </Dialog>
  )
}
