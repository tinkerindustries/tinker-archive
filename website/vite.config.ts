import { resolve } from "node:path"
import tailwindcss from "@tailwindcss/vite"
import react from "@vitejs/plugin-react"
import { defineConfig, type Plugin } from "vite"

const siteUrl = process.env.SITE_URL?.replace(/\/*$/, "/")

function socialTags(): Plugin {
  const title = "Tinker Archive"
  const description =
    "A free app for Windows, Mac and Linux that opens ZIP, RAR, 7z, tar and gzip files."
  const tags: Record<string, string> = {
    "og:type": "website",
    "og:title": title,
    "og:description": description,
    "og:locale": "en_AU",
    "og:image": `${siteUrl ?? "./"}social.png`,
    "og:image:width": "1200",
    "og:image:height": "630",
    "og:image:alt":
      "Tinker Archive’s window, with a ZIP file open and its photos listed.",
    ...(siteUrl && { "og:url": siteUrl }),
  }

  return {
    name: "social-tags",
    transformIndexHtml: () => [
      ...Object.entries(tags).map(([property, content]) => ({
        tag: "meta",
        attrs: { property, content },
      })),
      {
        tag: "meta",
        attrs: { name: "twitter:card", content: "summary_large_image" },
      },
      ...(siteUrl
        ? [{ tag: "link", attrs: { rel: "canonical", href: siteUrl } }]
        : []),
    ],
  }
}

export default defineConfig({
  base: "./",
  plugins: [react(), tailwindcss(), socialTags()],
  build: { license: { fileName: "licences/packages.md" } },
  resolve: {
    alias: {
      "@": resolve(import.meta.dirname, "./src"),
    },
  },
})
