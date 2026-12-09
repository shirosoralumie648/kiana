import { blend, contrastRatio, ensureContrast } from "./color"
import { resolveThemeVariant } from "./resolve"
import catppuccin from "./themes/catppuccin.json"
import daltonized from "./themes/daltonized.json"
import flexoki from "./themes/flexoki.json"
import github from "./themes/github.json"
import gruvbox from "./themes/gruvbox.json"
import highContrast from "./themes/high-contrast.json"
import islands from "./themes/kiana-islands.json"
import nord from "./themes/nord.json"
import oneDarkPro from "./themes/onedarkpro.json"
import tokyoNight from "./themes/tokyonight.json"
import vesper from "./themes/vesper.json"
import type { DesktopTheme, HexColor, ResolvedTheme, ThemeMode, ThemeVariant } from "./types"

export const DEFAULT_THEME_ID = "kiana-islands"
export const DEFAULT_THEME_MODE: ThemeMode = "dark"

const requiredCommon = ["neutral", "primary", "success", "warning", "error", "info"]
const requiredPalette = [...requiredCommon, "ink"]
const requiredSeeds = [...requiredCommon, "interactive", "diffAdd", "diffDelete"]
const hexColor = /^#(?:[\da-f]{3}|[\da-f]{4}|[\da-f]{6}|[\da-f]{8})$/i
const size = /^\d+(?:\.\d+)?(?:px|em|rem)$/
const colorFunction = /^rgba?\([\d.,% /]+\)$/
const variableReference = /^var\(--[a-z][a-z0-9-]*\)$/
const colorKeywords = new Set(["transparent", "currentColor"])

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
}

function isHex(value: unknown): value is HexColor {
  return typeof value === "string" && hexColor.test(value)
}

function parseVariant(value: unknown): ThemeVariant | undefined {
  if (!record(value) || (value.palette === undefined) === (value.seeds === undefined)) return

  const colors = value.palette ?? value.seeds
  const required = value.palette === undefined ? requiredSeeds : requiredPalette
  if (!record(colors) || !required.every((key) => isHex(colors[key]))) return
  if (!Object.values(colors).every(isHex)) return

  const overrides = value.overrides
  if (overrides !== undefined && (!record(overrides) || !Object.entries(overrides).every(([key, token]) =>
    /^[a-z][a-z0-9-]*$/.test(key) && typeof token === "string" &&
    (isHex(token) || size.test(token) || colorFunction.test(token) || variableReference.test(token) || colorKeywords.has(token)),
  ))) return

  return value as ThemeVariant
}

export function parseTheme(input: unknown): DesktopTheme | undefined {
  if (!record(input) || typeof input.id !== "string" || !/^[a-z][a-z0-9-]*$/.test(input.id)) return
  if (typeof input.name !== "string" || input.name.trim().length === 0) return
  const dark = parseVariant(input.dark)
  const light = parseVariant(input.light)
  if (!dark || !light) return
  return { id: input.id, name: input.name, dark, light }
}

const catalog = [
  islands, catppuccin, tokyoNight, github, nord, oneDarkPro, gruvbox, vesper, flexoki, highContrast, daltonized,
].map((input) => {
  const theme = parseTheme(input)
  if (!theme) throw new Error(`Invalid built-in theme: ${input.id}`)
  return theme
})

export const themes: readonly { id: string; name: string }[] = catalog.map(({ id, name }) => ({ id, name }))

function hex(value: unknown, fallback: HexColor): HexColor {
  return isHex(value) ? value : fallback
}

export function isThemeId(id: string): boolean {
  return catalog.some((theme) => theme.id === id)
}

export function isThemeMode(mode: unknown): mode is ThemeMode {
  return mode === "dark" || mode === "light"
}

const resolutions = new Map<string, Readonly<ResolvedTheme>>()

export function resolveTheme(id = DEFAULT_THEME_ID, mode: ThemeMode = DEFAULT_THEME_MODE): Readonly<ResolvedTheme> {
  const theme = catalog.find((entry) => entry.id === id) ?? catalog[0]
  const key = `${theme.id}/${mode}`
  const cached = resolutions.get(key)
  if (cached) return cached
  const resolved = Object.freeze(resolveDesktopVariant(theme[mode], mode))
  resolutions.set(key, resolved)
  return resolved
}

export function resolveDesktopVariant(variant: ThemeVariant, mode: ThemeMode): ResolvedTheme {
  const dark = mode === "dark"
  const source = resolveThemeVariant(variant, dark)
  const colors = variant.palette ?? variant.seeds
  const ink = variant.palette?.ink ?? (dark ? "#FFFFFF" : "#101010")
  const canvas = hex(source["kiana-canvas"], colors.neutral)
  const island = hex(source["kiana-island"], dark ? blend(ink, canvas, 0.04) : blend("#FFFFFF", canvas, 0.91))
  const elevated = hex(source["kiana-island-elevated"], blend(ink, island, 0.045))
  const activeStrip = hex(source["kiana-strip-active-bg"], blend(ink, canvas, 0.10))
  const accent = colors.interactive ?? colors.primary
  const verifying = variant.palette?.accent ?? (dark ? "#9876AA" : "#7B4EA0")
  const direction = contrastRatio("#FFFFFF", elevated) >= contrastRatio("#000000", elevated) ? "lighter" : "darker"
  const extreme = direction === "lighter" ? "#FFFFFF" : "#000000"
  const surfaces = [canvas, island, elevated, activeStrip]
  const readabilitySurface = surfaces.reduce((worst, surface) =>
    contrastRatio(extreme, surface) < contrastRatio(extreme, worst) ? surface : worst,
  )
  const readable = (color: HexColor) => ensureContrast(color, readabilitySurface, 4.5, direction)
  const muted = hex(source["kiana-text-muted"], hex(source["text-weak"], blend(ink, elevated, 0.70)))
  const kiana: ResolvedTheme = {
    "kiana-canvas": canvas,
    "kiana-island": island,
    "kiana-island-elevated": elevated,
    "kiana-island-border": blend(ink, island, dark ? 0.16 : 0.14),
    "kiana-island-radius": "8px",
    "kiana-island-gap": "6px",
    "kiana-strip-bg": canvas,
    "kiana-strip-active-bg": activeStrip,
    "kiana-text-strong": readable(ink),
    "kiana-text-base": readable(ink),
    "kiana-text-muted": readable(muted),
    "kiana-text-secondary": readable(muted),
    "kiana-text-subtle": blend(ink, island, 0.45),
    "kiana-focus-ring": accent,
    "kiana-pulse-thinking": colors.info,
    "kiana-pulse-executing": accent,
    "kiana-pulse-verifying": verifying,
    "kiana-pulse-waiting": colors.warning,
    "kiana-pulse-verified": colors.success,
    "kiana-pulse-failed": colors.error,
    "kiana-decision-bg": blend(accent, island, dark ? 0.08 : 0.06),
    "kiana-decision-border": blend(accent, island, 0.30),
    "kiana-gutter-agent-add": colors.success,
    "kiana-gutter-agent-mod": accent,
    "kiana-gutter-agent-stale": colors.warning,
    "kiana-accent": accent,
    "kiana-accent-text": readable(accent),
    "kiana-accent-contrast": contrastRatio("#FFFFFF", accent) >= contrastRatio("#000000", accent) ? "#FFFFFF" : "#000000",
    "kiana-success": readable(colors.success),
    "kiana-warning": readable(colors.warning),
    "kiana-error": readable(colors.error),
    "kiana-info": readable(colors.info),
    "kiana-diff-add": colors.diffAdd ?? blend(colors.success, island, 0.17),
    "kiana-diff-delete": colors.diffDelete ?? blend(colors.error, island, 0.17),
  }

  return { ...source, ...kiana, ...variant.overrides }
}

export function themeStyle(id = DEFAULT_THEME_ID, mode: ThemeMode = DEFAULT_THEME_MODE) {
  const tokens = resolveTheme(id, mode)
  return {
    "color-scheme": mode,
    ...Object.fromEntries(Object.entries(tokens)
      .filter(([key]) => /^(kiana-|syntax-|markdown-)/.test(key))
      .map(([key, value]) => [`--${key}`, resolveReference(tokens, value)])),
  }
}

function resolveReference(tokens: Readonly<ResolvedTheme>, value: string): string {
  const visited = new Set<string>()
  while (variableReference.test(value)) {
    const referenced = value.slice(6, -1)
    if (visited.has(referenced) || !Object.hasOwn(tokens, referenced)) break
    visited.add(referenced)
    value = tokens[referenced]
  }
  return value
}
