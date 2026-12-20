import * as React from "react"

type ToastVariant = "default" | "destructive"

export type ToastItem = {
  id: string
  title?: string
  description?: string
  variant?: ToastVariant
  duration?: number
}

type ToastState = { toasts: ToastItem[] }

const TOAST_LIMIT = 3

let memoryState: ToastState = { toasts: [] }
const listeners: Array<(state: ToastState) => void> = []
let counter = 0

function emit() {
  for (const listener of listeners) listener(memoryState)
}

export function dismissToast(id: string) {
  memoryState = { toasts: memoryState.toasts.filter((item) => item.id !== id) }
  emit()
}

export function toast(input: Omit<ToastItem, "id">) {
  counter += 1
  const id = String(counter)
  memoryState = {
    toasts: [{ id, ...input }, ...memoryState.toasts].slice(0, TOAST_LIMIT),
  }
  emit()
  return { id, dismiss: () => dismissToast(id) }
}

export function useToast() {
  const [state, setState] = React.useState<ToastState>(memoryState)

  React.useEffect(() => {
    listeners.push(setState)
    return () => {
      const index = listeners.indexOf(setState)
      if (index > -1) listeners.splice(index, 1)
    }
  }, [])

  return { toasts: state.toasts, toast, dismiss: dismissToast }
}
