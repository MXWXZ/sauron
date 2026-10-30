import { Trans } from "@lingui/react/macro"
import { memo, useLayoutEffect, useRef, useState } from "react"

import { Badge } from "@/components/ui/badge"
import { ModelBadges } from "./model-badges.tsx"

/** Minimum width of one badge, in characters before truncation. */
const MIN_BADGE_CHARS = 8

type BadgeMetrics = {
  /** Space between two badges, read from the container's gap. */
  gap: number
  /** Full width of every badge (text + chrome). */
  fullWidths: number[]
  /** Natural or truncate width, whichever is smaller. */
  minWidths: number[]
  /** Width of the ellipsis badge. */
  ellipsisWidth: number
}

type BadgeLayout = {
  /** Width in px for each visible badge, in model order. */
  widths: number[]
  /** Trailing models collapsed into the ellipsis badge. */
  hidden: number
}

let measureContext: CanvasRenderingContext2D | null = null
/** Text widths keyed by font + text; model ids repeat across rows. */
const textWidths = new Map<string, number>()

/** Lazily created canvas used to measure badge text. */
function getMeasureContext() {
  measureContext ??= document.createElement("canvas").getContext("2d")
  return measureContext
}

/**
 * Water-fill `space` evenly across badges: badges whose full width is below
 * the equal share keep it, and the surplus is redistributed until every badge
 * either fits or gets the remaining equal share. Returned widths never exceed
 * the full width.
 */
function distributeEvenly(fullWidths: number[], space: number): number[] {
  const sorted = [...fullWidths].sort((a, b) => a - b)
  let remaining = space
  for (let index = 0; index < sorted.length; index += 1) {
    const share = remaining / (sorted.length - index)
    if (sorted[index] > share) {
      return fullWidths.map((width) => Math.min(width, share))
    }
    remaining -= sorted[index]
  }
  return fullWidths.slice()
}

/**
 * Compute one-line badge widths for the available space:
 * - a badge never shrinks below its natural width or `MIN_BADGE_CHARS`,
 *   whichever is smaller (longer ids truncate with an ellipsis);
 * - if every badge fits at that minimum, all are shown and the remaining space
 *   is shared evenly until each badge is fully visible;
 * - otherwise the maximum number of badges that fit is shown next to an
 *   ellipsis badge, and the remaining space is shared among those badges.
 */
function computeLayout(metrics: BadgeMetrics, available: number): BadgeLayout {
  const { gap, fullWidths, minWidths, ellipsisWidth } = metrics
  const totalMin =
    minWidths.reduce((sum, width) => sum + width, 0) +
    (minWidths.length - 1) * gap
  if (totalMin <= available) {
    return {
      widths: distributeEvenly(
        fullWidths,
        available - (minWidths.length - 1) * gap
      ),
      hidden: 0,
    }
  }
  // Maximize the number of model badges shown next to the ellipsis badge.
  let visible = minWidths.length - 1
  let minSum = minWidths
    .slice(0, visible)
    .reduce((sum, width) => sum + width, 0)
  while (visible > 0 && minSum + visible * gap + ellipsisWidth > available) {
    visible -= 1
    minSum -= minWidths[visible]
  }
  const hidden = minWidths.length - visible
  if (visible === 0) {
    return { widths: [], hidden }
  }
  return {
    widths: distributeEvenly(
      fullWidths.slice(0, visible),
      available - ellipsisWidth - visible * gap
    ),
    hidden,
  }
}

/**
 * Model ids as a single line of badges in the table. Badge geometry is read
 * from a rendered badge, so the fit follows the shared Badge styles. Each
 * badge shrinks down to its natural width or `MIN_BADGE_CHARS`; when even those
 * minimums do not fit, as many badges as possible are shown next to one
 * ellipsis badge listing the hidden ids in its title. Leftover space is shared
 * evenly before badges truncate.
 */
export const ModelBadgeCell = memo(function ModelBadgeCell({
  models,
}: {
  models: string[]
}) {
  const containerRef = useRef<HTMLSpanElement>(null)
  const [layout, setLayout] = useState<BadgeLayout | null>(null)

  useLayoutEffect(() => {
    const container = containerRef.current
    const sample = container?.querySelector<HTMLElement>("[data-model-badge]")
    const context = getMeasureContext()
    if (!container || !sample || context === null) {
      return
    }
    // Read the geometry from the rendered badge and container: changes to the
    // shared Badge styles or the gap flow into the fit automatically.
    const containerStyle = getComputedStyle(container)
    const sampleStyle = getComputedStyle(sample)
    const gap = Number.parseFloat(containerStyle.columnGap) || 0
    const chrome =
      Number.parseFloat(sampleStyle.paddingLeft) +
      Number.parseFloat(sampleStyle.paddingRight) +
      Number.parseFloat(sampleStyle.borderLeftWidth) +
      Number.parseFloat(sampleStyle.borderRightWidth)
    const font = `${sampleStyle.fontStyle} ${sampleStyle.fontWeight} ${sampleStyle.fontSize} ${sampleStyle.fontFamily}`
    context.font = font
    const measure = (text: string) => {
      const key = `${font}\u0000${text}`
      const cached = textWidths.get(key)
      if (cached !== undefined) {
        return cached
      }
      const width = context.measureText(text).width
      textWidths.set(key, width)
      return width
    }
    const truncateWidth = measure("M".repeat(MIN_BADGE_CHARS)) + chrome
    const fullWidths = models.map((model) => measure(model) + chrome)
    const metrics: BadgeMetrics = {
      gap,
      fullWidths,
      minWidths: fullWidths.map((width) => Math.min(width, truncateWidth)),
      ellipsisWidth: measure("…") + chrome,
    }
    // A ResizeObserver reports the size once on observe; remembering the last
    // width keeps that initial callback from repeating the layout work.
    let lastWidth = -1
    const update = () => {
      const available = container.clientWidth
      if (available <= 0 || available === lastWidth) {
        return
      }
      lastWidth = available
      setLayout(computeLayout(metrics, available))
    }
    update()
    const observer = new ResizeObserver(update)
    observer.observe(container)
    return () => observer.disconnect()
  }, [models])

  // Ignore a layout computed for a previous model list.
  const active =
    layout !== null && layout.widths.length + layout.hidden === models.length
      ? layout
      : null
  const visible =
    active === null ? models : models.slice(0, models.length - active.hidden)
  const hiddenModels = active === null ? [] : models.slice(visible.length)

  if (models.length === 0) {
    return (
      <span className="flex justify-center text-muted-foreground">
        <Trans>No models</Trans>
      </span>
    )
  }

  return (
    <span
      ref={containerRef}
      className="flex w-full flex-nowrap items-center justify-center gap-1 overflow-hidden"
    >
      <ModelBadges models={visible} widths={active?.widths} />
      {hiddenModels.length > 0 && (
        <Badge
          data-model-badge=""
          variant="secondary"
          className="font-mono"
          title={hiddenModels.join(", ")}
        >
          …
        </Badge>
      )}
    </span>
  )
})
