import type { System } from "@/release"

export type Visitor = System | "phone" | "unknown"

export function detectVisitor(): Visitor {
  const ua = navigator.userAgent
  const isIpad = /Macintosh/.test(ua) && navigator.maxTouchPoints > 1

  if (isIpad || /Android|iPhone|iPad|iPod|Mobile/.test(ua)) return "phone"
  if (/Windows NT/.test(ua)) return "windows"
  if (/Macintosh/.test(ua)) return "macos"
  if (/Linux/.test(ua) && /x86_64|x64|amd64/.test(ua)) return "linux"
  return "unknown"
}
