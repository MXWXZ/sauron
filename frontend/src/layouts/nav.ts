import type { MessageDescriptor } from "@lingui/core"
import { msg } from "@lingui/core/macro"
import {
  Bot,
  FileClock,
  KeyRound,
  LayoutDashboard,
  Plug,
  Route,
  ScrollText,
  Settings,
  type LucideIcon,
} from "lucide-react"
import { matchPath } from "react-router"

import { routes } from "@/lib/routes"

export type NavItem = {
  title: MessageDescriptor
  url: string
  icon: LucideIcon
}

export const navMain: NavItem[] = [
  {
    title: msg`Dashboard`,
    url: routes.dashboard,
    icon: LayoutDashboard,
  },
  {
    title: msg`Request Logs`,
    url: routes.requestLogs,
    icon: ScrollText,
  },
  {
    title: msg`MCP Logs`,
    url: routes.mcpLogs,
    icon: FileClock,
  },
  {
    title: msg`Virtual Key`,
    url: routes.virtualKeys,
    icon: KeyRound,
  },
  {
    title: msg`Upstream LLM`,
    url: routes.upstreamLlms,
    icon: Bot,
  },
  {
    title: msg`Router Policy`,
    url: routes.routerPolicies,
    icon: Route,
  },
  {
    title: msg`Upstream MCP`,
    url: routes.upstreamMcps,
    icon: Plug,
  },
  {
    title: msg`Setting`,
    url: routes.setting,
    icon: Settings,
  },
]

// Prefix pattern: an item stays active for its child routes.
export function navItemPattern(item: NavItem) {
  return { path: item.url, end: false }
}

export function navItemFor(pathname: string) {
  return navMain.find((item) => matchPath(navItemPattern(item), pathname))
}
