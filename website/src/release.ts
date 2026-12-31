export const VERSION = "0.2.0"

export const REPO = "https://github.com/tinkerindustries/tinker-archive"

const FILES = `${REPO}/releases/download/v${VERSION}`

export type System = "windows" | "macos" | "linux"

export type Download = {
  label: string
  size: string
  url: string
}

export const downloads = {
  windowsSetup: {
    label: "Installer",
    size: "12 MB",
    url: `${FILES}/tinker-archive-${VERSION}-windows-x64-setup.exe`,
  },
  windowsZip: {
    label: "Zip",
    size: "13 MB",
    url: `${FILES}/tinker-archive-${VERSION}-windows-x64.zip`,
  },
  macosDmg: {
    label: "Disk image",
    size: "12 MB",
    url: `${FILES}/tinker-archive-${VERSION}-macos-arm64.dmg`,
  },
  linuxDeb: {
    label: ".deb",
    size: "12 MB",
    url: `${FILES}/tinker-archive_${VERSION}-1_amd64.deb`,
  },
  linuxAppImage: {
    label: "AppImage",
    size: "15 MB",
    url: `${FILES}/tinker-archive-${VERSION}-linux-x86_64.AppImage`,
  },
  linuxTar: {
    label: "tar.gz",
    size: "15 MB",
    url: `${FILES}/tinker-archive-${VERSION}-linux-x86_64.tar.gz`,
  },
} satisfies Record<string, Download>

export const CHECKSUMS = `${FILES}/SHA256SUMS`

export const systems: {
  id: System
  name: string
  main: Download
  all: Download[]
}[] = [
  {
    id: "windows",
    name: "Windows",
    main: downloads.windowsSetup,
    all: [downloads.windowsSetup, downloads.windowsZip],
  },
  {
    id: "macos",
    name: "Mac",
    main: downloads.macosDmg,
    all: [downloads.macosDmg],
  },
  {
    id: "linux",
    name: "Linux",
    main: downloads.linuxAppImage,
    all: [downloads.linuxDeb, downloads.linuxAppImage, downloads.linuxTar],
  },
]
