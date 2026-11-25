/** Character cap of the raw path shown in the detail dialog. */
export const PATH_MAX_CHARS = 32

/** Cut `text` to `max` characters, marking the cut with an ellipsis. */
export function truncateText(text: string, max: number): string {
  return text.length > max ? `${text.slice(0, max)}…` : text
}
