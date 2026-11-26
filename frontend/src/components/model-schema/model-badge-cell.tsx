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

/** Share `space` evenly, letting badges narrower than their share keep it. */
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
 * Compute one-line widths: badges shrink at most to their natural width or
 * `MIN_BADGE_CHARS`; if all fit, leftover space is shared evenly, otherwise as
 * many as possible fit next to an ellipsis badge.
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

/** Single-line model badges for table cells, collapsing overflow into `…`. */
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
    // Geometry comes from the rendered badge and container, so Badge style
    // changes flow into the fit automatically.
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
