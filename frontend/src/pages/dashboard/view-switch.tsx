import { Toggle } from "@base-ui/react/toggle"
import { ToggleGroup } from "@base-ui/react/toggle-group"
import { useLingui } from "@lingui/react/macro"
import { Plug, Sparkles } from "lucide-react"

import { cn } from "@/lib/utils"

/** Dashboard content views. */
export type DashboardView = "llm" | "mcp"

const TOGGLE_CLASS =
  "relative z-10 inline-flex h-full cursor-pointer items-center justify-center gap-1 rounded-full px-2.5 text-xs font-medium text-muted-foreground transition-colors select-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none data-pressed:text-background data-pressed:hover:text-background motion-reduce:transition-none"

const VIEWS = [
  { value: "llm", label: "LLM", icon: Sparkles },
  { value: "mcp", label: "MCP", icon: Plug },
] as const

/** Two-state LLM/MCP switch with a sliding thumb. */
export function ViewSwitch({
  view,
  onChange,
}: {
  view: DashboardView
  onChange: (view: DashboardView) => void
}) {
  const { t } = useLingui()
  return (
    <ToggleGroup
      aria-label={t`Dashboard view`}
      value={[view]}
      onValueChange={(value) => {
        const next = value[0]
        if (next === "llm" || next === "mcp") {
          onChange(next)
        }
      }}
      className="relative grid h-8 grid-cols-2 rounded-full bg-muted p-0.5 ring-1 ring-foreground/5"
    >
      <span
        aria-hidden
        className={cn(
          "absolute inset-y-0.5 left-0.5 w-[calc(50%-0.125rem)] rounded-full bg-foreground shadow-sm transition-transform duration-200 ease-out motion-reduce:transition-none",
          view === "mcp" && "translate-x-full"
        )}
      />
      {VIEWS.map(({ value, label, icon: Icon }) => (
        <Toggle key={value} value={value} className={TOGGLE_CLASS}>
          <Icon className="size-3.5" data-icon="inline-start" aria-hidden />
          {label}
        </Toggle>
      ))}
    </ToggleGroup>
  )
}
