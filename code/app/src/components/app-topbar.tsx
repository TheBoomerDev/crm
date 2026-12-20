import { LogOutIcon, MenuIcon, UserRoundIcon } from "lucide-react"
import { useTranslation } from "react-i18next"
import { useNavigate } from "react-router-dom"

import { GlobalSearch } from "@/components/global-search"
import { LanguageSwitcher } from "@/components/language-switcher"
import { ThemeToggle } from "@/components/theme-toggle"
import { Button } from "@/components/ui/button"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import { Separator } from "@/components/ui/separator"
import { useSession } from "@/features/auth/session"
import { useLogout } from "@/features/auth/use-auth"
import type { SessionUser } from "@/features/auth/types"

/**
 * Account menu: who is signed in, the way to the profile tab of `/settings`, and the only
 * "sign out" button in the app. Signing out only clears the session; the guard
 * turns that into the redirect to `/login`, so there is no navigation racing
 * with the request that revokes the cookies.
 */
function SignedInMenu({ user }: { user: SessionUser }) {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const signOut = useLogout()

  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          className="max-w-44 gap-2 px-2 font-normal"
          aria-label={t("auth:session.account")}
          title={user.name}
        >
          <UserRoundIcon className="size-4" aria-hidden="true" />
          <span className="hidden max-w-40 truncate text-sm lg:inline">{user.name}</span>
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-56">
        <DropdownMenuLabel className="font-normal">
          <span className="block truncate text-sm font-medium">{user.name}</span>
          <span className="block truncate text-xs text-muted-foreground">{user.email}</span>
        </DropdownMenuLabel>
        <DropdownMenuSeparator />
        <DropdownMenuItem onSelect={() => navigate("/settings?tab=profile")}>
          <UserRoundIcon className="size-4" aria-hidden="true" />
          {t("auth:session.profile")}
        </DropdownMenuItem>
        <DropdownMenuItem
          onSelect={() => signOut.mutate()}
          disabled={signOut.isPending}
          variant="destructive"
        >
          <LogOutIcon className="size-4" aria-hidden="true" />
          {signOut.isPending ? t("auth:session.signingOut") : t("auth:session.signOut")}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

/**
 * The account entry point. It renders nothing while the session is unknown, so
 * the shell keeps working in isolation (a test of the chrome, a focus mode) and
 * no query client is required until there is a user to sign out.
 */
function UserMenu() {
  const { user } = useSession()

  return user ? <SignedInMenu user={user} /> : null
}

export function AppTopbar({ onOpenMenu }: { onOpenMenu: () => void }) {
  const { t } = useTranslation()

  return (
    <header className="flex h-14 shrink-0 items-center gap-2 border-b bg-background px-3 md:px-4">
      <Button
        variant="ghost"
        size="icon-sm"
        className="md:hidden"
        onClick={onOpenMenu}
        aria-label={t("actions.openMenu")}
      >
        <MenuIcon className="size-4" aria-hidden="true" />
      </Button>

      <GlobalSearch />

      <div className="ml-auto flex items-center gap-1">
        <LanguageSwitcher />
        <ThemeToggle />
        <Separator orientation="vertical" className="mx-1 h-5" />
        <UserMenu />
      </div>
    </header>
  )
}
