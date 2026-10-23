import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"

/** Text truncated to one line; the full value shows in a tooltip. */
export function TruncatedTooltip({ text }: { text: string }) {
  return (
    <Tooltip>
      <TooltipTrigger render={<span className="block truncate" />}>
        {text}
      </TooltipTrigger>
      <TooltipContent className="max-w-md">
        <span className="break-all">{text}</span>
      </TooltipContent>
    </Tooltip>
  )
}
