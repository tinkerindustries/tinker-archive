import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog"
import { REPO } from "@/release"

export function GoodToKnow() {
  return (
    <dl>
      <div className="row">
        <dt>Speed</dt>
        <dd>
          A 400 MB ZIP took 1.09 seconds to extract on a Dell XPS 15 running
          Linux. <span className="whitespace-nowrap">7-Zip</span> 24.09 took
          2.40 seconds. <span className="whitespace-nowrap">7-Zip</span> is
          faster with some 7z files.{" "}
          <a className="link" href={`${REPO}/blob/main/docs/benchmarks.md`}>
            See every test
          </a>
        </dd>
      </div>
      <div className="row">
        <dt>Shortcut</dt>
        <dd>
          Right-click a file and choose Extract here. On Windows and Linux, turn
          this on in the app’s Settings first. On a Mac, it’s under Services.
        </dd>
      </div>
    </dl>
  )
}

export function GoodToKnowDialog() {
  return (
    <Dialog>
      <DialogTrigger className="link sm:hidden">Good to know</DialogTrigger>
      <DialogContent
        aria-describedby={undefined}
        className="max-h-[calc(100dvh-2rem)] overflow-y-auto p-6 text-base"
      >
        <DialogHeader>
          <DialogTitle className="text-xl leading-tight font-semibold">
            Good to know
          </DialogTitle>
        </DialogHeader>
        <GoodToKnow />
      </DialogContent>
    </Dialog>
  )
}
