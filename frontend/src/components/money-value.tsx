import { formatMoney } from "@/lib/money.ts"

/** Null-aware money display: a muted dash when there is no amount. */
export function MoneyValue({
  amount,
  currency,
  showCurrency = true,
}: {
  amount: string | null
  currency: string
  /** Append the currency code; disable when the header already names it. */
  showCurrency?: boolean
}) {
  if (amount === null) {
    return <span className="text-muted-foreground">—</span>
  }
  return (
    <span className="tabular-nums">
      {showCurrency ? formatMoney(amount, currency) : amount}
    </span>
  )
}
