import { SignUp } from "@clerk/clerk-react"
import { managedAuthEnabled } from "@/features/auth/managed-clerk"

export default function SignUpPage() {
  if (!managedAuthEnabled) return null
  return <div className="grid min-h-dvh place-items-center bg-muted/30 p-4"><SignUp routing="path" path="/sign-up" signInUrl="/login" fallbackRedirectUrl="/" /></div>
}
