// Component slots and state styling adapted from packages/ui (MIT).
import { Collapsible as KobalteCollapsible } from "@kobalte/core/collapsible"
import { Tabs as KobalteTabs } from "@kobalte/core/tabs"
import { Show, splitProps, type ComponentProps, type JSX, type ParentProps } from "solid-js"
import { Icon, type IconName } from "./Icon"

type Tone = "neutral" | "accent" | "success" | "warning" | "danger" | "info"

export interface ButtonProps extends ComponentProps<"button"> {
  variant?: "primary" | "secondary" | "ghost" | "danger"
  size?: "sm" | "md" | "icon"
  icon?: IconName
}

export function Button(props: ButtonProps) {
  const [local, attributes] = splitProps(props, ["variant", "size", "icon", "children"])
  return (
    <button
      type="button"
      {...attributes}
      data-kit="button"
      data-variant={local.variant ?? "secondary"}
      data-size={local.size ?? "md"}
    >
      <Show when={local.icon}>{(name) => <Icon name={name()} />}</Show>
      {local.children}
    </button>
  )
}

export interface BadgeProps extends ComponentProps<"span"> {
  variant?: Tone
}

export function Badge(props: BadgeProps) {
  const [local, attributes] = splitProps(props, ["variant"])
  return <span {...attributes} data-kit="badge" data-variant={local.variant ?? "neutral"} />
}

export interface CardProps extends ComponentProps<"section"> {
  variant?: Tone
}

export function Card(props: CardProps) {
  const [local, attributes] = splitProps(props, ["variant"])
  return <section {...attributes} data-kit="card" data-variant={local.variant ?? "neutral"} />
}

interface CollapsibleProps extends ParentProps {
  label: JSX.Element
  open?: boolean
  defaultOpen?: boolean
  disabled?: boolean
  onOpenChange?: (open: boolean) => void
  class?: string
}

export function Collapsible(props: CollapsibleProps) {
  return (
    <KobalteCollapsible
      data-kit="collapsible"
      class={props.class}
      open={props.open}
      defaultOpen={props.defaultOpen}
      disabled={props.disabled}
      onOpenChange={props.onOpenChange}
    >
      <KobalteCollapsible.Trigger data-kit="collapsible-trigger">
        <Icon name="chevron-right" />
        {props.label}
      </KobalteCollapsible.Trigger>
      <KobalteCollapsible.Content data-kit="collapsible-content">{props.children}</KobalteCollapsible.Content>
    </KobalteCollapsible>
  )
}

function TabsRoot(props: ComponentProps<typeof KobalteTabs>) {
  return <KobalteTabs {...props} data-kit="tabs" />
}

function TabsList(props: ComponentProps<typeof KobalteTabs.List>) {
  return <KobalteTabs.List {...props} data-kit="tab-list" />
}

function TabTrigger(props: ComponentProps<typeof KobalteTabs.Trigger>) {
  return <KobalteTabs.Trigger {...props} data-kit="tab-trigger" />
}

function TabContent(props: ComponentProps<typeof KobalteTabs.Content>) {
  return <KobalteTabs.Content {...props} data-kit="tab-content" />
}

export const Tabs = Object.assign(TabsRoot, {
  List: TabsList,
  Trigger: TabTrigger,
  Content: TabContent,
})
