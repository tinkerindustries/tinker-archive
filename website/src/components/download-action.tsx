import { useState } from "react"
import { ChevronDownIcon } from "lucide-react"

import { FirstOpenDialog } from "@/components/first-open-dialog"
import { Button } from "@/components/ui/button"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import type { Visitor } from "@/lib/platform"
import { downloads, systems, VERSION, type System } from "@/release"

type Props = {
  visitor: Visitor
  started: boolean
  onDownload: () => void
}

const STARTED = "Your download should have started."

export function DownloadAction({ visitor, started, onDownload }: Props) {
  if (visitor === "phone") return <SendToComputer />
  if (visitor === "unknown") {
    return <ChooseSystem started={started} onDownload={onDownload} />
  }

  const system = systems.find(({ id }) => id === visitor)!
  const intro = started
    ? STARTED
    : `Version ${VERSION}, ${system.main.size}${DETAIL[visitor]}.`

  return (
    <div className="action">
      <Button asChild size="xl">
        <a href={system.main.url} onClick={onDownload}>
          Download for {system.name}
        </a>
      </Button>
      <p className="note">
        <span aria-live="polite">{intro}</span> {WARNING[visitor]}{" "}
        <FirstOpenDialog system={visitor}>{HELP[visitor]}</FirstOpenDialog>
      </p>
    </div>
  )
}

const DETAIL: Record<System, string> = {
  windows: "",
  macos: ", for M1 Macs or newer",
  linux: " AppImage",
}

const WARNING: Record<System, string> = {
  windows: "Windows will warn you when you first open it.",
  macos: "Your Mac will warn you when you first open it.",
  linux: "On Ubuntu or Debian, take the .deb below.",
}

const HELP: Record<System, string> = {
  windows: "Here’s what to do",
  macos: "Here’s what to do",
  linux: "What Linux needs",
}

const CHOICES = [
  { name: "Windows", download: downloads.windowsSetup },
  { name: "Mac with Apple silicon", download: downloads.macosDmg },
  { name: "Ubuntu or Debian", download: downloads.linuxDeb },
  { name: "Other Linux", download: downloads.linuxAppImage },
]

function ChooseSystem({
  started,
  onDownload,
}: Pick<Props, "started" | "onDownload">) {
  return (
    <div className="action">
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button size="xl">
            Choose your download
            <ChevronDownIcon />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent className="min-w-64">
          {CHOICES.map(({ name, download }) => (
            <DropdownMenuItem
              key={name}
              asChild
              className="min-h-11 cursor-pointer justify-between px-3 text-base"
            >
              <a href={download.url} onClick={onDownload}>
                {name}
                <span className="text-muted-foreground">{download.size}</span>
              </a>
            </DropdownMenuItem>
          ))}
        </DropdownMenuContent>
      </DropdownMenu>
      <p className="note">
        <span aria-live="polite">
          {started ? STARTED : `Version ${VERSION}.`}
        </span>{" "}
        Windows and macOS will warn you when you first open it.{" "}
        <FirstOpenDialog system="windows">Here’s what to do</FirstOpenDialog>
      </p>
    </div>
  )
}

function SendToComputer() {
  const [message, setMessage] = useState("There’s no phone or tablet version.")
  const canShare = "share" in navigator

  async function send() {
    const url = window.location.href
    if (canShare) {
      await navigator.share({ title: "Tinker Archive", url }).catch(() => {})
      return
    }
    try {
      await navigator.clipboard.writeText(url)
      setMessage("Link copied. Paste it somewhere you can open on a computer.")
    } catch {
      setMessage("Copy the link from your browser’s address bar.")
    }
  }

  return (
    <div className="action">
      <Button size="xl" onClick={send}>
        {canShare ? "Send this to your computer" : "Copy the link to this page"}
      </Button>
      <p className="note" aria-live="polite">
        {message}
      </p>
    </div>
  )
}
