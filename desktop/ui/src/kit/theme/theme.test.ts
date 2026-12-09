import { describe, expect, it } from "vitest"
import { contrastRatio } from "./color"
import { parseTheme, resolveDesktopVariant, resolveTheme, themes, themeStyle } from "./registry"
import islands from "./themes/kiana-islands.json"
import type { HexColor } from "./types"

describe("desktop theme registry", () => {
  it("preserves the specification's exact Islands overrides in each mode", () => {
    expect(resolveTheme()).toBe(resolveTheme("kiana-islands", "dark"))
    expect(resolveTheme("unavailable", "dark")).toBe(resolveTheme())

    for (const mode of ["dark", "light"] as const) {
      const style = themeStyle("kiana-islands", mode)
      expect(style["color-scheme"]).toBe(mode)
      for (const [key, value] of Object.entries(islands[mode].overrides)) {
        expect(resolveTheme("kiana-islands", mode)[key]).toBe(value)
        expect(style).toHaveProperty(`--${key}`, value)
      }
    }
  })

  it("resolves all built-in palettes into distinct workbench and syntax tokens", () => {
    expect(themes.map((theme) => theme.id)).toEqual([
      "kiana-islands", "catppuccin", "tokyonight", "github", "nord", "onedarkpro",
      "gruvbox", "vesper", "flexoki", "high-contrast", "daltonized",
    ])
    for (const { id } of themes) {
      const dark = resolveTheme(id, "dark")
      const light = resolveTheme(id, "light")
      expect(dark["kiana-canvas"]).not.toBe(light["kiana-canvas"])
      expect(dark["kiana-island-radius"]).toBe("8px")
      expect(themeStyle(id, "dark")).toHaveProperty("--syntax-comment", expect.stringMatching(/^#/))
      expect(light["kiana-diff-add"]).not.toBe(light["kiana-diff-delete"])
    }
    expect(resolveTheme("github", "dark")["syntax-string"]).toBe("#39c5cf")
  })

  it("meets AA for text and button foregrounds in both Islands modes and accessible modes", () => {
    for (const id of ["kiana-islands", "high-contrast", "daltonized"]) {
      for (const mode of ["dark", "light"] as const) {
        const theme = resolveTheme(id, mode)
        const background = theme["kiana-island-elevated"] as HexColor
        for (const role of ["text-strong", "text-base", "text-secondary", "success", "warning", "error"]) {
          expect(contrastRatio(theme[`kiana-${role}`] as HexColor, background), `${id} ${mode} ${role}`).toBeGreaterThanOrEqual(4.5)
        }
        expect(contrastRatio(theme["kiana-accent-contrast"] as HexColor, theme["kiana-accent"] as HexColor))
          .toBeGreaterThanOrEqual(4.5)
      }
    }
  })

  it("parses seed formats and rejects malformed or resource-bearing themes", () => {
    expect(parseTheme({ ...islands, dark: { palette: {} } })).toBeUndefined()
    expect(parseTheme({ ...islands, id: " bad id" })).toBeUndefined()
    expect(parseTheme({
      ...islands,
      dark: { ...islands.dark, overrides: { "kiana-canvas": "url(tracker)" } },
    })).toBeUndefined()

    const seeds = { ...islands.dark.palette }
    const parsed = parseTheme({ ...islands, dark: { seeds } })
    expect(parsed).toBeDefined()
    expect(resolveDesktopVariant(parsed!.dark, "dark")).toHaveProperty("kiana-canvas", "#191A1C")
  })
})
