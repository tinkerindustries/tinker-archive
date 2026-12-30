import { cn } from "@/lib/utils"

const TICKS = Array.from({ length: 10 }, (_, i) => ({
  x: i * 10,
  height: i === 0 ? 20 : i === 5 ? 14 : 8,
}))

function Ticks({ id, width }: { id: string; width: number }) {
  return (
    <svg className="block h-5 w-full" shapeRendering="crispEdges">
      <pattern id={id} width="100" height="20" patternUnits="userSpaceOnUse">
        {TICKS.map(({ x, height }) => (
          <rect
            key={x}
            x={x}
            y={20 - height}
            width={width}
            height={height}
            fill="currentColor"
          />
        ))}
      </pattern>
      <rect width="100%" height="20" fill={`url(#${id})`} />
    </svg>
  )
}

export function Ruler({ filled }: { filled: boolean }) {
  return (
    <div aria-hidden="true" className="relative z-10 bg-mat pt-2">
      <div className="text-mat-tick">
        <Ticks id="ruler-idle" width={1} />
      </div>
      <div
        className={cn(
          "absolute inset-x-0 bottom-0 border-b-3 border-signal text-signal transition-[clip-path] duration-700 ease-out",
          filled ? "[clip-path:inset(0)]" : "[clip-path:inset(0_100%_0_0)]"
        )}
      >
        <div className="-mb-[3px]">
          <Ticks id="ruler-filled" width={2} />
        </div>
      </div>
    </div>
  )
}
