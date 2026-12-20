import { cn } from "@/lib/utils"

/**
 * Hueso de carga. Pulso de opacidad (no de layout) a 1.6 s: suficiente para
 * leerse como «trabajando» sin convertirse en ruido. El pulso se apaga con
 * `prefers-reduced-motion` desde `index.css` (docs/UI_UX §12).
 */
function Skeleton({ className, ...props }: React.ComponentProps<"div">) {
  return (
    <div
      data-slot="skeleton"
      aria-hidden="true"
      className={cn("animate-skeleton rounded-md bg-accent", className)}
      {...props}
    />
  )
}

export { Skeleton }
