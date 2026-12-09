export type HexColor = `#${string}`

export interface OklchColor {
  l: number
  c: number
  h: number
}

interface SeedColors {
  neutral: HexColor
  primary: HexColor
  success: HexColor
  warning: HexColor
  error: HexColor
  info: HexColor
}

export interface ThemeSeedColors extends SeedColors {
  interactive: HexColor
  diffAdd: HexColor
  diffDelete: HexColor
}

export interface ThemePaletteColors extends SeedColors {
  ink: HexColor
  accent?: HexColor
  interactive?: HexColor
  diffAdd?: HexColor
  diffDelete?: HexColor
}

type ThemeColors =
  | { seeds: ThemeSeedColors; palette?: never }
  | { palette: ThemePaletteColors; seeds?: never }

export type ColorValue = string
export type ResolvedTheme = Record<string, ColorValue>
export type ThemeVariant = ThemeColors & { overrides?: ResolvedTheme }
export type ThemeMode = "dark" | "light"

export interface DesktopTheme {
  name: string
  id: string
  dark: ThemeVariant
  light: ThemeVariant
}
