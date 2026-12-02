import { Toggle } from "@base-ui/react/toggle"
import { ToggleGroup } from "@base-ui/react/toggle-group"
import { useLingui } from "@lingui/react/macro"
import { Gauge, Plug, Sparkles, type LucideIcon } from "lucide-react"

/** Dashboard content views. */
export type DashboardView = "scheduler" | "llm" | "mcp"

/** View opened when the dashboard page mounts. */
export const DEFAULT_DASHBOARD_VIEW: DashboardView = "scheduler"

const TOGGLE_CLASS =
  "relative z-10 inline-flex h-full cursor-pointer items-center justify-center gap-1 rounded-full px-2.5 text-xs font-medium text-muted-foreground transition-colors select-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none data-pressed:text-background data-pressed:hover:text-background motion-reduce:transition-none"

/** One option of a `PillSwitch`. */
export type PillSwitchItem<T extends string> = {
  value: T
  label: string
  icon: LucideIcon
}

/**
 * Pill-shaped segmented control with a sliding thumb, shared by the dashboard
 * view switch and the trend dialog view switch.
 */
export function PillSwitch<T extends string>({
  items,
  value,
  onChange,
  ariaLabel,
}: {
  items: readonly PillSwitchItem<T>[]
  value: T
  onChange: (value: T) => void
  ariaLabel: string
}) {
  const activeIndex = Math.max(
    0,
    items.findIndex((item) => item.value === value)
  )

  return (
    <ToggleGroup
      aria-label={ariaLabel}
      value={[value]}
      onValueChange={(next) => {
        const item = items.find((candidate) => candidate.value === next[0])
        if (item) {
          onChange(item.value)
        }
      }}
      style={{
        gridTemplateColumns: `repeat(${items.length}, minmax(0, 1fr))`,
      }}
      className="relative grid h-8 rounded-full bg-muted p-0.5 ring-1 ring-foreground/5"
    >
      <span
        aria-hidden
        style={{
          width: `calc((100% - 0.25rem) / ${items.length})`,
          transform: `translateX(${activeIndex * 100}%)`,
        }}
        className="absolute inset-y-0.5 left-0.5 rounded-full bg-foreground shadow-sm transition-transform duration-200 ease-out motion-reduce:transition-none"
      />
      {items.map(({ value: itemValue, label, icon: Icon }) => (
        <Toggle key={itemValue} value={itemValue} className={TOGGLE_CLASS}>
          <Icon className="size-3.5" data-icon="inline-start" aria-hidden />
          {label}
        </Toggle>
      ))}
    </ToggleGroup>
  )
}

/** Scheduler/LLM/MCP switch with a sliding thumb. */
export function ViewSwitch({
  view,
  onChange,
}: {
  view: DashboardView
  onChange: (view: DashboardView) => void
}) {
  const { t } = useLingui()
  const views: readonly PillSwitchItem<DashboardView>[] = [
    { value: "scheduler", label: t`Scheduler`, icon: Gauge },
    { value: "llm", label: t`LLM`, icon: Sparkles },
    { value: "mcp", label: t`MCP`, icon: Plug },
  ]
  return (
    <PillSwitch
      items={views}
      value={view}
      onChange={onChange}
      ariaLabel={t`Dashboard view`}
    />
  )
}
