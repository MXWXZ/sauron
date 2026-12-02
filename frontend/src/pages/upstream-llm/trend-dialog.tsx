import { useLingui } from "@lingui/react/macro"
import { Gauge, Sparkles } from "lucide-react"
import { useState } from "react"

import { Dialog, DialogContent } from "@/components/ui/dialog"
import type { StatisticsTimeRange } from "../dashboard/api.ts"
import { TrendDialogBody } from "../dashboard/index.tsx"
import { SchedulerTrendDialogBody } from "../dashboard/scheduler-dashboard.tsx"
import { useStatisticsTimeRange } from "../dashboard/shared.tsx"
import { PillSwitch, type PillSwitchItem } from "../dashboard/view-switch.tsx"
import type { UpstreamLlmListItem } from "./api.ts"

/** Range both trend views start from. */
const INITIAL_TREND_RANGE: StatisticsTimeRange = { kind: "preset", range: "1h" }

/** Trend views of one upstream. */
type TrendView = "scheduler" | "llm"

/**
 * Per-upstream trend window: LLM request statistics and scheduler load with
 * a dashboard-style switch and one time range shared by both views.
 */
export function UpstreamLlmTrendDialog({
  open,
  onOpenChange,
  onClosed,
  llm,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  /** Called after the close animation, so the next open starts fresh. */
  onClosed: () => void
  llm: UpstreamLlmListItem
}) {
  const { t } = useLingui()
  const [view, setView] = useState<TrendView>("llm")
  const range = useStatisticsTimeRange(INITIAL_TREND_RANGE)
  const views: readonly PillSwitchItem<TrendView>[] = [
    { value: "scheduler", label: t`Scheduler`, icon: Gauge },
    { value: "llm", label: t`LLM`, icon: Sparkles },
  ]
  const leading = (
    <PillSwitch
      items={views}
      value={view}
      onChange={setView}
      ariaLabel={t`Trend view`}
    />
  )

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      onOpenChangeComplete={(next) => {
        if (!next) {
          onClosed()
        }
      }}
    >
      <DialogContent className="sm:max-w-3xl">
        {view === "llm" ? (
          <TrendDialogBody
            target={{ id: llm.id, name: llm.name }}
            groupBy="upstream"
            initialTimeRange={INITIAL_TREND_RANGE}
            refetchInterval={false}
            range={range}
            leading={leading}
          />
        ) : (
          <SchedulerTrendDialogBody
            target={llm}
            initialTimeRange={INITIAL_TREND_RANGE}
            refetchInterval={false}
            range={range}
            leading={leading}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}
