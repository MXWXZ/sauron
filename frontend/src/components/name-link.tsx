import type { ReactNode } from "react"

/** Hyperlink-styled button opening a related entity's detail dialog. */
export function NameLink({
  onClick,
  children,
}: {
  onClick: () => void
  children: ReactNode
}) {
  return (
    <button
      type="button"
      className="text-left text-blue-600 underline-offset-4 hover:underline dark:text-blue-400"
      onClick={onClick}
    >
      {children}
    </button>
  )
}
