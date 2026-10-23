import { useLingui } from "@lingui/react/macro"

import { MultiSelectFilter } from "@/components/multi-select-filter.tsx"

/** Enable-state choices, in a fixed order so query keys stay stable. */
const ENABLE_STATES = [true, false] as const

/** Multi-select Enabled/Disabled filter shared by the list pages. */
export function EnabledFilter({
  selected,
  onChange,
}: {
  selected: boolean[]
  onChange: (values: boolean[]) => void
}) {
  const { t } = useLingui()
  return (
    <MultiSelectFilter
      label={t`Enabled`}
      options={ENABLE_STATES.map((state) => ({
        value: String(state),
        label: state ? t`Enabled` : t`Disabled`,
        badgeVariant: state ? "green" : "gray",
      }))}
      selected={selected.map(String)}
      onChange={(values) => onChange(values.map((value) => value === "true"))}
    />
  )
}
