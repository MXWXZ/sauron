import { useLingui } from "@lingui/react"
import { Link, useMatch } from "react-router"

import {
  Sidebar,
  SidebarContent,
  SidebarGroup,
  SidebarGroupContent,
  SidebarHeader,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarRail,
} from "@/components/ui/sidebar"
import { version } from "../../package.json"
import { routes } from "@/lib/routes"
import { navItemPattern, navMain, type NavItem } from "./nav.ts"

function NavItemButton({ item }: { item: NavItem }) {
  const match = useMatch(navItemPattern(item))
  const { i18n } = useLingui()

  return (
    <SidebarMenuItem>
      <SidebarMenuButton
        isActive={match !== null}
        render={<Link to={item.url} />}
      >
        <item.icon />
        {i18n._(item.title)}
      </SidebarMenuButton>
    </SidebarMenuItem>
  )
}

export function AppSidebar() {
  return (
    <Sidebar>
      <SidebarHeader>
        <Link
          to={routes.dashboard}
          className="flex items-center gap-2 rounded-md p-2 hover:bg-sidebar-accent"
        >
          <div className="flex aspect-square size-8 shrink-0 items-center justify-center rounded-lg bg-sidebar-primary">
            <img src="/sauron.svg" alt="" className="size-4" />
          </div>
          <div className="grid flex-1 text-left text-sm leading-tight">
            <span className="truncate font-medium">Sauron</span>
            <span className="truncate text-xs">v{version}</span>
          </div>
        </Link>
      </SidebarHeader>
      <SidebarContent>
        <SidebarGroup>
          <SidebarGroupContent>
            <SidebarMenu>
              {navMain.map((item) => (
                <NavItemButton key={item.url} item={item} />
              ))}
            </SidebarMenu>
          </SidebarGroupContent>
        </SidebarGroup>
      </SidebarContent>
      <SidebarRail />
    </Sidebar>
  )
}
