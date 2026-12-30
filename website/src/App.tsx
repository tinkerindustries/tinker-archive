import { useState } from "react"

import slintDark from "@/assets/made-with-slint-dark.svg"
import slintLight from "@/assets/made-with-slint-light.svg"
import { AppWindow } from "@/components/app-window"
import { DownloadAction } from "@/components/download-action"
import { GoodToKnow, GoodToKnowDialog } from "@/components/good-to-know"
import { Mark } from "@/components/mark"
import { Ruler } from "@/components/ruler"
import { detectVisitor } from "@/lib/platform"
import { REPO, systems } from "@/release"

const visitor = detectVisitor()

export default function App() {
  const [started, setStarted] = useState(false)
  const onDownload = () => setStarted(true)

  return (
    <div className="page">
      <header className="mat">
        <div className="mat-grid">
          <div className="pitch">
            <p className="brand">
              <Mark />
              Tinker Archive
            </p>
            <h1>
              Open the <span className="text-on-mat-muted">.rar</span> someone
              sent you
            </h1>
            <p className="lede">
              Tinker Archive is a free app for Windows, Mac and Linux. It opens
              ZIP, RAR, 7z, tar and gzip files and takes out what’s inside. It
              can’t create archives.
            </p>
            <DownloadAction
              visitor={visitor}
              started={started}
              onDownload={onDownload}
            />
          </div>
          <AppWindow />
        </div>
        <Ruler filled={started} />
      </header>

      <main className="paper">
        <section aria-labelledby="downloads">
          <div className="strip">
            <h2 id="downloads">All downloads</h2>
            <GoodToKnowDialog />
          </div>
          <dl>
            {systems.map(({ id, name, all }) => (
              <div key={id} className="row">
                <dt>{name}</dt>
                <dd className="flex flex-wrap gap-x-5">
                  {all.map(({ label, size, url }) => (
                    <span key={url} className="whitespace-nowrap">
                      <a className="link" href={url} onClick={onDownload}>
                        {label}
                      </a>
                      <span className="text-muted-foreground max-sm:hidden">
                        {" "}
                        {size}
                      </span>
                    </span>
                  ))}
                </dd>
              </div>
            ))}
          </dl>
          <p className="aside">
            Each one includes <code>tka</code>, the command line tool.
          </p>
        </section>

        <section aria-labelledby="good-to-know" className="max-sm:hidden">
          <div className="strip">
            <h2 id="good-to-know">Good to know</h2>
          </div>
          <GoodToKnow />
        </section>
      </main>

      <footer className="foot">
        <p>
          The app’s own{" "}
          <a className="link" href={REPO}>
            code
          </a>{" "}
          is MIT. RAR support has{" "}
          <a
            className="link"
            href={`${REPO}/blob/main/crates/unrar/LICENSE.md`}
          >
            its own licence
          </a>
          .
        </p>
        <a href="https://slint.dev" className="shrink-0">
          <picture>
            <source media="(prefers-color-scheme: dark)" srcSet={slintDark} />
            <img
              src={slintLight}
              width={87}
              height={40}
              alt="Made with Slint"
            />
          </picture>
        </a>
      </footer>
    </div>
  )
}
