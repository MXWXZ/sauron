/** Controls that keep their own click behavior inside a clickable row. */
const INTERACTIVE_SELECTOR = [
  "button",
  "a",
  "input",
  "select",
  "textarea",
  "label",
  "summary",
  "[contenteditable='true']",
  "[role='button']",
  "[role='checkbox']",
  "[role='switch']",
  "[role='radio']",
  "[role='option']",
  "[role='menuitem']",
].join(", ")

/**
 * Whether the event target belongs to an interactive control. Row-level click
 * handlers use this to toggle selection without hijacking the checkbox,
 * switch and action buttons inside the row.
 */
export function isInteractiveTarget(target: EventTarget | null): boolean {
  return (
    target instanceof Element && target.closest(INTERACTIVE_SELECTOR) !== null
  )
}
