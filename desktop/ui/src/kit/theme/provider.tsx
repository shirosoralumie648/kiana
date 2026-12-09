import { createContext, createEffect, createSignal, onCleanup, useContext, type ParentProps } from "solid-js"
import {
  DEFAULT_THEME_ID, DEFAULT_THEME_MODE, isThemeId, isThemeMode, themeStyle,
} from "./registry"
import type { ThemeMode } from "./types"

const storageKey = "kiana.desktop.theme"

interface ThemeControls {
  themeId: () => string
  mode: () => ThemeMode
  setThemeId: (id: string) => void
  setMode: (mode: ThemeMode) => void
}

interface ThemeProviderProps extends ParentProps {
  initialTheme?: string
  initialMode?: ThemeMode
  persist?: boolean
  applyToDocument?: boolean
}

function readPreference(): { id?: string; mode?: ThemeMode } {
  try {
    const input = JSON.parse(window.localStorage.getItem(storageKey) ?? "null")
    return {
      id: typeof input?.id === "string" && isThemeId(input.id) ? input.id : undefined,
      mode: isThemeMode(input?.mode) ? input.mode : undefined,
    }
  } catch {
    return {}
  }
}

const ThemeContext = createContext<ThemeControls>()

export function ThemeProvider(props: ThemeProviderProps) {
  const saved = props.persist ? readPreference() : {}
  const [themeId, setThemeId] = createSignal(saved.id ?? props.initialTheme ?? DEFAULT_THEME_ID)
  const [mode, setMode] = createSignal(saved.mode ?? props.initialMode ?? DEFAULT_THEME_MODE)
  const controls: ThemeControls = {
    themeId,
    mode,
    setThemeId(id) {
      if (isThemeId(id)) setThemeId(id)
    },
    setMode,
  }

  if (props.applyToDocument !== false && typeof document !== "undefined") {
    const root = document.documentElement
    const previous = new Map<string, string>()
    const previousId = root.dataset.kianaTheme
    const previousMode = root.dataset.kianaMode

    createEffect(() => {
      const vars = themeStyle(themeId(), mode())
      for (const [name, value] of Object.entries(vars)) {
        if (!previous.has(name)) previous.set(name, root.style.getPropertyValue(name))
        root.style.setProperty(name, value)
      }
      root.dataset.kianaTheme = themeId()
      root.dataset.kianaMode = mode()
    })

    onCleanup(() => {
      for (const [name, value] of previous) {
        if (value) root.style.setProperty(name, value)
        else root.style.removeProperty(name)
      }
      if (previousId === undefined) delete root.dataset.kianaTheme
      else root.dataset.kianaTheme = previousId
      if (previousMode === undefined) delete root.dataset.kianaMode
      else root.dataset.kianaMode = previousMode
    })
  }

  if (props.persist) {
    createEffect(() => {
      const preference = JSON.stringify({ id: themeId(), mode: mode() })
      try {
        window.localStorage.setItem(storageKey, preference)
      } catch {
        // The current theme remains usable when the webview denies storage.
      }
    })
  }

  return <ThemeContext.Provider value={controls}>{props.children}</ThemeContext.Provider>
}

export function useTheme(): ThemeControls {
  const controls = useContext(ThemeContext)
  if (!controls) throw new Error("ThemeProvider is required.")
  return controls
}
