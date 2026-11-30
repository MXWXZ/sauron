import { Trans, useLingui } from "@lingui/react/macro"

import { FormRow } from "@/components/form-row.tsx"
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import {
  ENDPOINTS,
  canonicalEndpoints,
  type UpstreamLlmEndpoint,
} from "./api.ts"
import { EndpointBadge } from "./provider-badge.tsx"

/**
 * Endpoint multi-select: the dropdown lists the gateway endpoint ids, and the
 * selected ones render as protocol-colored badges with a remove button.
 */
export function EndpointsSelect({
  value,
  onChange,
  label,
}: {
  value: UpstreamLlmEndpoint[]
  onChange: (endpoints: UpstreamLlmEndpoint[]) => void
  /** Accessible name of the trigger. */
  label: string
}) {
  const selected = new Set(value)

  function toggle(endpoint: UpstreamLlmEndpoint, checked: boolean) {
    const next = new Set(value)
    if (checked) {
      next.add(endpoint)
    } else {
      next.delete(endpoint)
    }
    onChange(canonicalEndpoints([...next]))
  }

  return (
    <DropdownMenu>
      {/* Non-native trigger so the badges can carry their own buttons. */}
      <DropdownMenuTrigger
        nativeButton={false}
        render={<div />}
        aria-label={label}
        aria-required
        className="flex min-h-9 w-full cursor-pointer flex-wrap items-center gap-1 rounded-md border border-input bg-transparent px-2.5 py-1 text-sm shadow-xs transition-[color,box-shadow] outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30"
      >
        {value.length === 0 ? (
          <span className="px-1 text-muted-foreground">
            <Trans>Select endpoints</Trans>
          </span>
        ) : (
          value.map((endpoint) => (
            <EndpointBadge
              key={endpoint}
              endpoint={endpoint}
              onRemove={() => toggle(endpoint, false)}
            />
          ))
        )}
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="min-w-52">
        {ENDPOINTS.map((endpoint) => (
          <DropdownMenuCheckboxItem
            key={endpoint}
            checked={selected.has(endpoint)}
            onCheckedChange={(checked) => toggle(endpoint, checked)}
          >
            {endpoint}
          </DropdownMenuCheckboxItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

/** The default upstream endpoints, rendered as a required form row. */
export function EndpointsField({
  value,
  onChange,
}: {
  value: UpstreamLlmEndpoint[]
  onChange: (endpoints: UpstreamLlmEndpoint[]) => void
}) {
  const { t } = useLingui()
  return (
    <FormRow label={<Trans>Endpoints</Trans>} required>
      <EndpointsSelect value={value} onChange={onChange} label={t`Endpoints`} />
    </FormRow>
  )
}
