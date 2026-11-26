import { Trans, useLingui } from "@lingui/react/macro"
import { Braces, Search } from "lucide-react"
import { useMemo, useState } from "react"

import { CheckRow } from "@/components/check-row.tsx"
import { IconButton } from "@/components/icon-button.tsx"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupInput,
} from "@/components/ui/input-group"
import { useSelectionSet } from "@/lib/use-selection-set.ts"
import type { McpTools } from "./api.ts"
import { ToolSchemaDialog } from "./tool-schema-dialog.tsx"

/**
 * Tool picker: every fetched tool starts enabled, and unchecked tools are
 * stored with `disable` set. Existing disable flags seed the initial state.
 */
export function ToolSelectDialog({
  open,
  onOpenChange,
  tools,
  onApply,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  tools: McpTools
  onApply: (tools: McpTools) => void
}) {
  const { t } = useLingui()
  const [search, setSearch] = useState("")
  const [schemaTool, setSchemaTool] = useState<string | null>(null)

  const entries = useMemo(() => Object.entries(tools), [tools])
  const query = search.trim().toLowerCase()
  const filtered = useMemo(
    () => entries.filter(([name]) => name.toLowerCase().includes(query)),
    [entries, query]
  )
  const enabledNames = useMemo(
    () => entries.filter(([, tool]) => !tool.disable).map(([name]) => name),
    [entries]
  )
  const filteredNames = useMemo(
    () => filtered.map(([name]) => name),
    [filtered]
  )
  const { selected, allSelected, someSelected, setSelection } = useSelectionSet(
    filteredNames,
    enabledNames
  )
  const enabledCount = selected.size
  const disabledCount = entries.length - enabledCount

  /** Persist the whole fetched set, with unchecked tools stored as disabled. */
  function handleApply() {
    const next: McpTools = {}
    for (const [name, tool] of entries) {
      next[name] = { ...tool, disable: !selected.has(name) }
    }
    onApply(next)
    onOpenChange(false)
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>
            <Trans>Select tools</Trans>
          </DialogTitle>
        </DialogHeader>
        <div className="flex flex-col gap-3 py-4">
          <p className="text-sm text-muted-foreground">
            <Trans>
              Enabled {enabledCount} · Disabled {disabledCount}
            </Trans>
          </p>
          <InputGroup>
            <InputGroupAddon>
              <Search />
            </InputGroupAddon>
            <InputGroupInput
              placeholder={t`Search tools`}
              aria-label={t`Search tools`}
              autoFocus
              value={search}
              onChange={(event) => setSearch(event.target.value)}
            />
          </InputGroup>
          <div className="max-h-64 overflow-y-auto rounded-md border">
            {filtered.length === 0 ? (
              <p className="p-4 text-center text-sm text-muted-foreground">
                <Trans>No tools found</Trans>
              </p>
            ) : (
              <ul className="divide-y">
                <CheckRow
                  ariaLabel={t`Select all`}
                  checked={allSelected}
                  indeterminate={someSelected}
                  onToggle={(checked) => setSelection(filteredNames, checked)}
                >
                  <span className="text-sm font-medium">
                    <Trans>Select all</Trans>
                  </span>
                </CheckRow>
                {filtered.map(([name, tool]) => (
                  <CheckRow
                    key={name}
                    ariaLabel={name}
                    checked={selected.has(name)}
                    onToggle={(checked) => setSelection([name], checked)}
                  >
                    <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                      <span
                        className="min-w-0 truncate font-mono text-xs"
                        title={name}
                      >
                        {name}
                      </span>
                      {tool.description && (
                        <span className="min-w-0 text-xs break-words text-muted-foreground">
                          {tool.description}
                        </span>
                      )}
                    </span>
                    {/* Opening the schema must not toggle the row. */}
                    <span
                      onClick={(event) => event.stopPropagation()}
                      onMouseDown={(event) => event.stopPropagation()}
                    >
                      <IconButton
                        icon={Braces}
                        label={t`View tool schema`}
                        variant="ghost"
                        size="icon-xs"
                        onClick={() => setSchemaTool(name)}
                      />
                    </span>
                  </CheckRow>
                ))}
              </ul>
            )}
          </div>
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            <Trans>Cancel</Trans>
          </Button>
          <Button onClick={handleApply}>
            <Trans>Apply</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
      {schemaTool !== null && tools[schemaTool] && (
        <ToolSchemaDialog
          open
          onOpenChange={(open) => {
            if (!open) {
              setSchemaTool(null)
            }
          }}
          name={schemaTool}
          tool={tools[schemaTool]}
        />
      )}
    </Dialog>
  )
}
