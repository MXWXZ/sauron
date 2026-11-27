import { Toggle } from "@base-ui/react/toggle"
import { ToggleGroup } from "@base-ui/react/toggle-group"
import { useLingui } from "@lingui/react/macro"
import { Gauge, Plug, Sparkles } from "lucide-react"

/** Dashboard content views. */
export type DashboardView = "scheduler" | "llm" | "mcp"

/** View opened when the dashboard page mounts. */
export const DEFAULT_DASHBOARD_VIEW: DashboardView = "scheduler"

const TOGGLE_CLASS =
  "relative z-10 inline-flex h-full cursor-pointer items-center justify-center gap-1 rounded-full px-2.5 text-xs font-medium text-muted-foreground transition-colors select-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none data-pressed:text-background data-pressed:hover:text-background motion-reduce:transition-none"

/** Three-state scheduler/LLM/MCP switch with a sliding thumb. */
export function ViewSwitch({
  view,
  onChange,
}: {
  view: DashboardView
  onChange: (view: DashboardView) => void
}) {
  const { t } = useLingui()
  const views = [
    { value: "scheduler", label: t`Scheduler`, icon: Gauge },
    { value: "llm", label: t`LLM`, icon: Sparkles },
    { value: "mcp", label: t`MCP`, icon: Plug },
  ] as const
  const activeIndex = Math.max(
    0,
    views.findIndex((item) => item.value === view)
  )

  return (
    <ToggleGroup
      aria-label={t`Dashboard view`}
      value={[view]}
      onValueChange={(value) => {
        const next = views.find((item) => item.value === value[0])
        if (next) {
          onChange(next.value)
        }
      }}
      style={{
        gridTemplateColumns: `repeat(${views.length}, minmax(0, 1fr))`,
      }}
      className="relative grid h-8 rounded-full bg-muted p-0.5 ring-1 ring-foreground/5"
    >
      <span
        aria-hidden
        style={{
          width: `calc((100% - 0.25rem) / ${views.length})`,
          transform: `translateX(${activeIndex * 100}%)`,
        }}
        className="absolute inset-y-0.5 left-0.5 rounded-full bg-foreground shadow-sm transition-transform duration-200 ease-out motion-reduce:transition-none"
      />
      {views.map(({ value, label, icon: Icon }) => (
        <Toggle key={value} value={value} className={TOGGLE_CLASS}>
          <Icon className="size-3.5" data-icon="inline-start" aria-hidden />
          {label}
        </Toggle>
      ))}
    </ToggleGroup>
  )
}
