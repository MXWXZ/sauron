import type { MessageDescriptor } from "@lingui/core"
import { msg } from "@lingui/core/macro"

import type { RouterPolicyConversion } from "./api.ts"

/** Localized labels of the three conversion modes. */
export const CONVERSION_LABELS: Record<
  RouterPolicyConversion,
  MessageDescriptor
> = {
  never: msg`Never`,
  native_first: msg`Native first`,
  always: msg`Always`,
}
