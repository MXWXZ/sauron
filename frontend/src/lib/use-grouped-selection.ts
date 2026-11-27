import { useCallback, useMemo, useState } from "react"

/** Selected item names per group id. */
export type GroupedSelection = Record<string, string[]>

/**
 * Draft selection for an expandable grouped checklist: items toggle
 * individually, a group toggles between none and all, and empty groups drop
 * out of the record.
 */
export function useGroupedSelection() {
  const [selected, setSelected] = useState<GroupedSelection>({})

  const toggleItem = useCallback((groupId: string, item: string) => {
    setSelected((prev) => {
      const items = prev[groupId] ?? []
      const next = items.includes(item)
        ? items.filter((current) => current !== item)
        : [...items, item]
      const result = { ...prev }
      if (next.length === 0) {
        delete result[groupId]
      } else {
        result[groupId] = next
      }
      return result
    })
  }, [])

  const toggleGroup = useCallback(
    (groupId: string, items: string[], allSelected: boolean) => {
      setSelected((prev) => {
        const result = { ...prev }
        if (allSelected || items.length === 0) {
          delete result[groupId]
        } else {
          result[groupId] = [...items]
        }
        return result
      })
    },
    []
  )

  const selectedCount = useMemo(
    () =>
      Object.values(selected).reduce((count, items) => count + items.length, 0),
    [selected]
  )

  return { selected, toggleItem, toggleGroup, selectedCount }
}
