# Tinker Archive website

A one-page site built with Vite, React, TypeScript, Tailwind and shadcn/ui. It makes no requests to other sites and has
no analytics.

    pnpm install
    pnpm dev
    pnpm build
    pnpm preview

`pnpm build` checks the types and writes the site to `dist`. Every path in it is relative, so it can be hosted in any
folder. Before a change goes in, run `pnpm lint` and `pnpm format` too.

## A new release

Change `VERSION` in [`src/release.ts`](src/release.ts). The file names and links follow from it. Check the sizes in the
same file against the release.

## Publishing

The site is at https://archive.tinkerindustries.co, on Cloudflare Workers, set up in [`wrangler.jsonc`](wrangler.jsonc).
To publish what is in this folder:

    pnpm build
    npx wrangler deploy

The link previews need the site's full address. It is in `vite.config.ts`, and `SITE_URL` replaces it for a build that
goes somewhere else.

`no-transform` in [`public/_headers`](public/_headers) keeps Cloudflare from adding its analytics script to the page.

## Pictures and licences

- The screenshots in `src/assets/shots` are of the real app, saved as lossless WebP. `public/social.png` is the page's
  own top half.
- The font's licence is in `public/licences`. The build adds the licences of the bundled packages beside it.
- The "Made with Slint" badge is Slint's own artwork, under CC BY-ND 4.0. Do not change it. The app's licence from Slint
  asks for it on the download page.
- Colours come from `crates/gui/ui/theme.slint`.

## The layout

The page fits in one window from 375 by 667 up. When the window is smaller, or the text is larger, it scrolls. Check the
sizes again after changing any text.
