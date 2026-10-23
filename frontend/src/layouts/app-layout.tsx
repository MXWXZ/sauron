import { useLingui } from "@lingui/react"
import { Outlet, useLocation } from "react-router"

import { LocaleSwitcher } from "@/components/locale-switcher.tsx"
import {
  Breadcrumb,
  BreadcrumbItem,
  BreadcrumbList,
  BreadcrumbPage,
} from "@/components/ui/breadcrumb"
import { Separator } from "@/components/ui/separator"
import {
  SidebarInset,
  SidebarProvider,
  SidebarTrigger,
} from "@/components/ui/sidebar"
import { AppSidebar } from "./app-sidebar.tsx"
import { navItemFor } from "./nav.ts"

export function AppLayout() {
  const { pathname } = useLocation()
  const { i18n } = useLingui()
  const current = navItemFor(pathname)

  return (
    <SidebarProvider>
      <AppSidebar />
      <SidebarInset>
        <header className="flex h-16 shrink-0 items-center gap-2 border-b px-4">
          <SidebarTrigger className="-ml-1" />
          <Separator
            orientation="vertical"
            className="mr-2 data-vertical:h-4 data-vertical:self-auto"
          />
          <Breadcrumb>
            <BreadcrumbList>
              <BreadcrumbItem>
                <BreadcrumbPage>
                  {current && i18n._(current.title)}
                </BreadcrumbPage>
              </BreadcrumbItem>
            </BreadcrumbList>
          </Breadcrumb>
          <LocaleSwitcher className="ml-auto" />
        </header>
        <Outlet />
      </SidebarInset>
    </SidebarProvider>
  )
}
