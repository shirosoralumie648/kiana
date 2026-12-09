// Overlay primitives adapted from packages/ui (MIT).
import { ContextMenu as KobalteContextMenu } from "@kobalte/core/context-menu"
import { Dialog as KobalteDialog } from "@kobalte/core/dialog"
import { Toast as KobalteToast, toaster } from "@kobalte/core/toast"
import { Tooltip as KobalteTooltip } from "@kobalte/core/tooltip"
import { createSignal, For, Show, splitProps, type ComponentProps, type JSX, type ParentProps } from "solid-js"
import { Icon } from "./Icon"

interface DialogProps extends ParentProps<Pick<
  ComponentProps<typeof KobalteDialog.Content>, "onOpenAutoFocus" | "onCloseAutoFocus"
>> {
  open?: boolean
  defaultOpen?: boolean
  onOpenChange?: (open: boolean) => void
  trigger?: JSX.Element
  title: JSX.Element
  description?: JSX.Element
  closeLabel: string
  class?: string
  mount?: Node
  preventBackdropDismiss?: boolean
}

export function Dialog(props: DialogProps) {
  return (
    <KobalteDialog
      open={props.open}
      defaultOpen={props.defaultOpen}
      onOpenChange={props.onOpenChange}
      translations={{ dismiss: props.closeLabel }}
    >
      <Show when={props.trigger}>
        <KobalteDialog.Trigger data-kit="button">{props.trigger}</KobalteDialog.Trigger>
      </Show>
      <KobalteDialog.Portal mount={props.mount}>
        <KobalteDialog.Overlay data-kit="dialog-overlay" />
        <KobalteDialog.Content
          data-kit="dialog"
          aria-modal="true"
          class={props.class}
          onOpenAutoFocus={props.onOpenAutoFocus}
          onCloseAutoFocus={props.onCloseAutoFocus}
          onPointerDownOutside={(event) => {
            if (props.preventBackdropDismiss) event.preventDefault()
          }}
        >
          <header data-kit="dialog-header">
            <div>
              <KobalteDialog.Title as="h2" data-kit="dialog-title">{props.title}</KobalteDialog.Title>
              <Show when={props.description}>
                <KobalteDialog.Description data-kit="dialog-description">{props.description}</KobalteDialog.Description>
              </Show>
            </div>
            <KobalteDialog.CloseButton data-kit="button" data-variant="ghost" data-size="icon" aria-label={props.closeLabel}>
              <Icon name="close" />
            </KobalteDialog.CloseButton>
          </header>
          <div data-kit="dialog-body">{props.children}</div>
        </KobalteDialog.Content>
      </KobalteDialog.Portal>
    </KobalteDialog>
  )
}

interface TooltipProps extends ParentProps<ComponentProps<typeof KobalteTooltip>> {
  content: JSX.Element
  label?: string
  mount?: Node
}

export function Tooltip(props: TooltipProps) {
  const [local, root] = splitProps(props, ["content", "label", "mount", "children"])
  return (
    <KobalteTooltip gutter={6} openDelay={400} {...root}>
      <KobalteTooltip.Trigger aria-label={local.label} data-kit="tooltip-trigger">
        {local.children}
      </KobalteTooltip.Trigger>
      <KobalteTooltip.Portal mount={local.mount}>
        <KobalteTooltip.Content data-kit="tooltip">{local.content}</KobalteTooltip.Content>
      </KobalteTooltip.Portal>
    </KobalteTooltip>
  )
}

interface ContextMenuItem {
  label: string
  disabled?: boolean
  onSelect: () => void
}

interface ContextMenuProps extends ParentProps {
  label: string
  items: readonly ContextMenuItem[]
  mount?: Node
}

export function ContextMenu(props: ContextMenuProps) {
  const [open, setOpen] = createSignal(false)

  function openFromButton(trigger: HTMLButtonElement) {
    const { left, bottom } = trigger.getBoundingClientRect()
    trigger.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: left, clientY: bottom }))
  }

  return (
    <KobalteContextMenu onOpenChange={setOpen}>
      <KobalteContextMenu.Trigger
        as="button"
        type="button"
        data-kit="button"
        data-variant="ghost"
        aria-label={props.label}
        aria-haspopup="menu"
        aria-expanded={open()}
        onClick={(event) => openFromButton(event.currentTarget)}
        onKeyDown={(event) => {
          if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
            event.preventDefault()
            openFromButton(event.currentTarget)
          }
        }}
      >
        {props.children}
      </KobalteContextMenu.Trigger>
      <KobalteContextMenu.Portal mount={props.mount}>
        <KobalteContextMenu.Content data-kit="context-menu" aria-label={props.label}>
          <For each={props.items}>{(item) => (
            <KobalteContextMenu.Item data-kit="context-item" disabled={item.disabled} onSelect={item.onSelect}>
              {item.label}
            </KobalteContextMenu.Item>
          )}</For>
        </KobalteContextMenu.Content>
      </KobalteContextMenu.Portal>
    </KobalteContextMenu>
  )
}

interface ToastMessage {
  title: string
  description?: string
  closeLabel: string
  persistent?: boolean
  priority?: "low" | "high"
  variant?: "neutral" | "success" | "warning" | "danger"
}

function ToastRegion(props: { label: string; regionId?: string }) {
  return (
    <KobalteToast.Region aria-label={props.label} regionId={props.regionId} topLayer data-kit="toast-region">
      <KobalteToast.List data-kit="toast-list" />
    </KobalteToast.Region>
  )
}

function showToast(message: ToastMessage, region?: string) {
  return toaster.show(({ toastId }) => (
    <KobalteToast
      toastId={toastId}
      priority={message.priority ?? "low"}
      persistent={message.persistent}
      translations={{ close: message.closeLabel }}
      data-kit="toast"
      data-variant={message.variant ?? "neutral"}
    >
      <div>
        <KobalteToast.Title>{message.title}</KobalteToast.Title>
        <Show when={message.description}>
          <KobalteToast.Description>{message.description}</KobalteToast.Description>
        </Show>
      </div>
      <KobalteToast.CloseButton data-kit="button" data-size="icon" data-variant="ghost" aria-label={message.closeLabel}>
        <Icon name="close" />
      </KobalteToast.CloseButton>
    </KobalteToast>
  ), { region })
}

export const Toast = { Region: ToastRegion, show: showToast, dismiss: toaster.dismiss }
