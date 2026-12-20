import { useEffect, useRef, useState } from "react"

/**
 * Cuándo enseñar el esqueleto de carga (docs/UI_UX §12).
 *
 * Dos reglas que evitan el parpadeo, medidas contra respuestas reales del CRM
 * (las listas tardan 80-400 ms; las fichas, hasta 900 ms):
 *
 * - **`delay`**: por debajo de ~150 ms no se pinta esqueleto. Un placeholder que
 *   aparece y desaparece en dos frames se lee como un fallo, no como carga.
 * - **`minVisible`**: si se pinta, se queda al menos ~300 ms. Es el mismo motivo
 *   al revés: un esqueleto que dura 40 ms es un destello.
 *
 * Devuelve `true` sólo cuando el esqueleto debe estar en pantalla. El estado de
 * carga real (`aria-busy`, el botón del `PageHeader`) no depende de esto: la
 * accesibilidad no espera al temporizador.
 */
export function useDeferredPending(
  isPending: boolean,
  { delay = 150, minVisible = 300 }: { delay?: number; minVisible?: number } = {}
): boolean {
  const [visible, setVisible] = useState(false)
  const shownAt = useRef(0)
  const visibleRef = useRef(false)

  useEffect(() => {
    visibleRef.current = visible
  }, [visible])

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined

    if (isPending) {
      if (!visibleRef.current) {
        timer = setTimeout(() => {
          shownAt.current = Date.now()
          setVisible(true)
        }, delay)
      }
      return () => {
        if (timer) clearTimeout(timer)
      }
    }

    if (!visibleRef.current) return
    const remaining = minVisible - (Date.now() - shownAt.current)
    if (remaining <= 0) {
      setVisible(false)
      return
    }
    timer = setTimeout(() => setVisible(false), remaining)
    return () => {
      if (timer) clearTimeout(timer)
    }
  }, [isPending, delay, minVisible])

  return visible
}
