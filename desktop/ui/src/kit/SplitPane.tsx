import { createSignal, createUniqueId, type JSX } from "solid-js"

interface SplitPaneProps {
  first: JSX.Element
  second: JSX.Element
  label: string
  orientation?: "horizontal" | "vertical"
  initialSize?: number
  min?: number
  max?: number
  class?: string
  onResize?: (percent: number) => void
}

type Drag = {
  id: number
  start: number
  percent: number
  extent: number
  sign: 1 | -1
}

export function SplitPane(props: SplitPaneProps) {
  const firstId = createUniqueId()
  const [size, setSize] = createSignal(props.initialSize ?? 50)
  const min = () => Math.min(99, Math.max(1, props.min ?? 15))
  const max = () => Math.max(min(), Math.min(99, props.max ?? 85))
  const clamp = (value: number) => Math.max(min(), Math.min(max(), value))
  const position = () => clamp(size())
  const vertical = () => props.orientation === "vertical"
  let container: HTMLDivElement | undefined
  let drag: Drag | undefined

  function resize(next: number) {
    const clamped = clamp(next)
    if (position() === clamped) return
    setSize(clamped)
    props.onResize?.(clamped)
  }

  function inlineSign(): 1 | -1 {
    return !vertical() && container && getComputedStyle(container).direction === "rtl" ? -1 : 1
  }

  function startDrag(event: PointerEvent & { currentTarget: HTMLDivElement }) {
    if (event.button !== 0 || drag || !container) return
    const { width, height } = container.getBoundingClientRect()
    const extent = vertical() ? height : width
    if (extent <= 0) return
    drag = {
      id: event.pointerId,
      start: vertical() ? event.clientY : event.clientX,
      percent: position(),
      extent,
      sign: inlineSign(),
    }
    event.currentTarget.setPointerCapture(event.pointerId)
  }

  function moveDrag(event: PointerEvent) {
    if (!drag || drag.id !== event.pointerId) return
    const coordinate = vertical() ? event.clientY : event.clientX
    resize(drag.percent + drag.sign * ((coordinate - drag.start) * 100) / drag.extent)
  }

  function endDrag(event: PointerEvent) {
    if (drag?.id === event.pointerId) drag = undefined
  }

  function handleKey(event: KeyboardEvent) {
    const step = event.shiftKey ? 10 : 2
    const increase = vertical() ? "ArrowDown" : "ArrowRight"
    const decrease = vertical() ? "ArrowUp" : "ArrowLeft"

    if (event.key === "Home") resize(min())
    else if (event.key === "End") resize(max())
    else if (event.key === increase) resize(position() + inlineSign() * step)
    else if (event.key === decrease) resize(position() - inlineSign() * step)
    else return

    event.preventDefault()
  }

  return (
    <div
      ref={container}
      class={props.class}
      data-kit="split-pane"
      data-orientation={vertical() ? "vertical" : "horizontal"}
      style={{ "--kiana-split": `${position()}%` }}
    >
      <div id={firstId} data-kit="split-panel">{props.first}</div>
      <div
        data-kit="split-handle"
        role="separator"
        tabIndex={0}
        aria-label={props.label}
        aria-controls={firstId}
        aria-orientation={vertical() ? "horizontal" : "vertical"}
        aria-valuemin={min()}
        aria-valuemax={max()}
        aria-valuenow={Math.round(position())}
        onPointerDown={startDrag}
        onPointerMove={moveDrag}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        onLostPointerCapture={endDrag}
        onKeyDown={handleKey}
      />
      <div data-kit="split-panel">{props.second}</div>
    </div>
  )
}
