import { createSignal } from "solid-js"
import { render } from "solid-js/web"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import {
  Badge, Button, Card, Collapsible, ContextMenu, Dialog, Icon,
  SplitPane, Tabs, ThemeProvider, Toast, Tooltip, useTheme,
} from "./index"

const cleanups: (() => void)[] = []

beforeEach(() => {
  const storage = new Map<string, string>()
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => storage.get(key) ?? null,
    setItem: (key: string, value: string) => storage.set(key, value),
  })
  vi.spyOn(window, "scrollTo").mockImplementation(() => {})
})

function mount(view: Parameters<typeof render>[0]) {
  const container = document.createElement("div")
  document.body.append(container)
  cleanups.push(() => container.remove())
  cleanups.push(render(view, container))
  return container
}

afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

describe("accessible kit primitives", () => {
  it("preserves native button defaults and labels icons on demand", () => {
    const click = vi.fn()
    const container = mount(() => (
      <form>
        <Button icon="plus" onClick={click}>Add item</Button>
        <Icon name="warning" label="Warning" />
        <Button disabled onClick={click}>Disabled</Button>
      </form>
    ))
    const [enabled, disabled] = container.querySelectorAll("button")
    expect(enabled.type).toBe("button")
    expect(enabled.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true")
    expect(container.querySelector('[role="img"]')?.getAttribute("aria-label")).toBe("Warning")
    enabled.click()
    disabled.click()
    expect(click).toHaveBeenCalledTimes(1)
  })

  it("preserves status text within cards and associates the tooltip with its trigger", () => {
    const container = mount(() => (
      <Card aria-label="Change review" variant="warning">
        <Badge variant="warning">Needs review</Badge>
        <Tooltip open content="Files are grouped by behavior">Review grouping</Tooltip>
      </Card>
    ))
    const card = container.querySelector('[aria-label="Change review"]')!
    expect(card.getAttribute("data-variant")).toBe("warning")
    expect(card.querySelector('[data-kit="badge"]')?.textContent).toBe("Needs review")

    const trigger = card.querySelector("button")!
    const hint = document.getElementById(trigger.getAttribute("aria-describedby")!)!
    expect(hint.getAttribute("role")).toBe("tooltip")
    expect(hint.textContent).toBe("Files are grouped by behavior")
  })

  it("discloses content through a labelled button and synchronizes tab selection", () => {
    const container = mount(() => (
      <>
        <Collapsible label="Read steps"><p>Step detail</p></Collapsible>
        <Tabs defaultValue="first">
          <Tabs.List aria-label="Editor mode">
            <Tabs.Trigger value="first">Code</Tabs.Trigger>
            <Tabs.Trigger value="second">Diff</Tabs.Trigger>
          </Tabs.List>
          <Tabs.Content value="first">Code content</Tabs.Content>
          <Tabs.Content value="second">Diff content</Tabs.Content>
        </Tabs>
      </>
    ))

    const disclosure = container.querySelector<HTMLButtonElement>('[data-kit="collapsible-trigger"]')!
    expect(disclosure.getAttribute("aria-expanded")).toBe("false")
    disclosure.click()
    expect(disclosure.getAttribute("aria-expanded")).toBe("true")
    expect(container.querySelector('[data-kit="collapsible-content"]')?.textContent).toBe("Step detail")
    const [code, diff] = container.querySelectorAll<HTMLButtonElement>('[role="tab"]')
    expect(code.getAttribute("aria-selected")).toBe("true")
    diff.click()
    expect(diff.getAttribute("aria-selected")).toBe("true")
    expect(container.querySelector('[role="tabpanel"]')?.textContent).toBe("Diff content")
  })

  it("renders and dismisses a semantically labelled dialog", () => {
    const container = mount(() => (
      <Dialog title="Select a file" trigger="Choose file" closeLabel="Close picker">
        <label>File path <input /></label>
      </Dialog>
    ))
    container.querySelector<HTMLButtonElement>("button")!.click()
    const dialog = document.querySelector<HTMLElement>('[role="dialog"]')!
    expect(dialog.getAttribute("aria-modal")).toBe("true")
    expect(document.getElementById(dialog.getAttribute("aria-labelledby")!)?.textContent).toBe("Select a file")
    dialog.querySelector<HTMLButtonElement>('[aria-label="Close picker"]')!.click()
    expect(document.querySelector('[role="dialog"]')).toBeNull()
  })

  it("opens the context menu by keyboard and fires enabled item actions", async () => {
    const selected = vi.fn()
    const container = mount(() => (
      <ContextMenu label="File actions" items={[{ label: "Open", onSelect: selected }]}>
        <Icon name="file" />
      </ContextMenu>
    ))
    const button = container.querySelector<HTMLButtonElement>("button")!
    button.focus()
    button.dispatchEvent(new KeyboardEvent("keydown", { key: "F10", shiftKey: true, bubbles: true }))
    await vi.waitFor(() => expect(document.querySelector('[role="menuitem"]')?.textContent).toBe("Open"))
    expect(button.getAttribute("aria-expanded")).toBe("true")
    document.querySelector<HTMLElement>('[role="menuitem"]')!.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    )
    expect(selected).toHaveBeenCalledOnce()
  })

  it("renders a labelled toast region and dismisses an announced notification", async () => {
    const container = mount(() => (
      <Toast.Region label="Workbench notifications" regionId="test-region" />
    ))
    Toast.show({ title: "Layout saved", closeLabel: "Dismiss notice", persistent: true }, "test-region")
    const region = container.querySelector('[role="region"]')!
    expect(region.getAttribute("aria-label")).toBe("Workbench notifications")
    await vi.waitFor(() => expect(region.querySelector('[data-kit="toast"]')?.textContent).toBe("Layout saved"))
    region.querySelector<HTMLButtonElement>('[aria-label="Dismiss notice"]')!.click()
    await vi.waitFor(() => expect(region.querySelector('[data-kit="toast"]')).toBeNull())
  })

  it("moves the splitter by keyboard within its declared bounds", () => {
    const changed = vi.fn()
    const container = mount(() => (
      <SplitPane first="Project" second="Editor" label="Project width" min={15} max={70} onResize={changed} />
    ))
    const divider = container.querySelector<HTMLElement>('[role="separator"]')!
    expect(divider.getAttribute("aria-orientation")).toBe("vertical")
    expect(divider.getAttribute("aria-valuenow")).toBe("50")
    expect(document.getElementById(divider.getAttribute("aria-controls")!)?.textContent).toBe("Project")
    divider.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }))
    expect(divider.getAttribute("aria-valuenow")).toBe("52")
    divider.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true }))
    expect(divider.getAttribute("aria-valuenow")).toBe("70")
    divider.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }))
    expect(changed.mock.calls).toEqual([[52], [70]])
  })

  it("applies theme changes and restores a saved selection on remount", () => {
    const [visible, setVisible] = createSignal(true)
    function Toggles() {
      const theme = useTheme()
      return <button onClick={() => {
        theme.setThemeId("nord")
        theme.setMode("light")
      }}>{theme.themeId()} {theme.mode()}</button>
    }
    const container = mount(() => (
      <>{visible() && <ThemeProvider persist><Toggles /></ThemeProvider>}</>
    ))

    const root = document.documentElement
    expect(root.dataset.kianaMode).toBe("dark")
    expect(root.style.getPropertyValue("--kiana-canvas")).toBe("#191A1C")
    container.querySelector("button")!.click()
    expect(root.dataset.kianaTheme).toBe("nord")
    expect(root.dataset.kianaMode).toBe("light")
    setVisible(false)
    expect(root.dataset.kianaTheme).toBeUndefined()
    setVisible(true)
    expect(container.textContent).toBe("nord light")
  })
})
