import browsingDark from "@/assets/shots/browsing-dark.webp"
import browsingLight from "@/assets/shots/browsing-light.webp"
import smallDark from "@/assets/shots/small-dark.webp"
import smallLight from "@/assets/shots/small-light.webp"

const DARK = "(prefers-color-scheme: dark)"
const NARROW = "(max-width: 639px)"

export function AppWindow() {
  return (
    <div className="app-window-space">
      <div className="app-window">
        <div aria-hidden="true" className="flex h-6 items-center gap-1.5 px-3">
          <i className="size-2.5 rounded-full bg-control" />
          <i className="size-2.5 rounded-full bg-control" />
          <i className="size-2.5 rounded-full bg-control" />
        </div>
        <picture>
          <source
            media={`${NARROW} and ${DARK}`}
            srcSet={smallDark}
            width={800}
            height={600}
          />
          <source media={NARROW} srcSet={smallLight} width={800} height={600} />
          <source media={DARK} srcSet={browsingDark} />
          <img
            src={browsingLight}
            width={1440}
            height={1080}
            className="block h-auto w-full"
            alt="Tinker Archive with a file called Iceland trip.zip open. It lists the folders and photos inside, says they will go to a folder in Downloads, and has a yellow Extract all button."
          />
        </picture>
      </div>
    </div>
  )
}
