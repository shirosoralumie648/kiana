// Selected vector artwork adapted from packages/ui/src/icons (MIT).
import { splitProps, type ComponentProps } from "solid-js"

const artwork = {
  folder: {
    viewBox: "0 0 16 16",
    draw: () => <path d="M1.5 13.5V2.5H5.5L8.5 5.5H14.5V13.5H1.5Z" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>,
  },
  network: {
    viewBox: "0 0 16 16",
    draw: () => (
      <>
        <path d="M2.5 1.5V12.2484H6.75M2.5 4.74838H6.75" stroke="currentColor"/>
        <rect x="8.5" y="3.2168" width="6" height="3" fill="none" stroke="currentColor"/>
        <rect x="8.5" y="10.75" width="6" height="3" fill="none" stroke="currentColor"/>
      </>
    ),
  },
  list: {
    viewBox: "0 0 16 16",
    draw: () => <path d="M8.5 4.5H14.5M8.5 11.5H14.5M1.5 2.5V6.5H5.5V2.5H1.5ZM1.5 9.5V13.5H5.5V9.5H1.5Z" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>,
  },
  bot: {
    viewBox: "0 0 20 20",
    draw: () => <path d="M13.332 8.7487C11.4911 8.7487 9.9987 7.25631 9.9987 5.41536M6.66536 11.2487C8.50631 11.2487 9.9987 12.7411 9.9987 14.582M9.9987 2.78209L9.9987 17.0658M16.004 15.0475C17.1255 14.5876 17.9154 13.4849 17.9154 12.1978C17.9154 11.3363 17.5615 10.5575 16.9913 9.9987C17.5615 9.43991 17.9154 8.66108 17.9154 7.79962C17.9154 6.21199 16.7136 4.90504 15.1702 4.73878C14.7858 3.21216 13.4039 2.08203 11.758 2.08203C11.1171 2.08203 10.5162 2.25337 9.9987 2.55275C9.48117 2.25337 8.88032 2.08203 8.23944 2.08203C6.59353 2.08203 5.21157 3.21216 4.82722 4.73878C3.28377 4.90504 2.08203 6.21199 2.08203 7.79962C2.08203 8.66108 2.43585 9.43991 3.00609 9.9987C2.43585 10.5575 2.08203 11.3363 2.08203 12.1978C2.08203 13.4849 2.87191 14.5876 3.99339 15.0475C4.46688 16.7033 5.9917 17.9154 7.79962 17.9154C8.61335 17.9154 9.36972 17.6698 9.9987 17.2488C10.6277 17.6698 11.384 17.9154 12.1978 17.9154C14.0057 17.9154 15.5305 16.7033 16.004 15.0475Z" stroke="currentColor"/>,
  },
  plan: {
    viewBox: "0 0 20 20",
    draw: () => <path d="M9.58342 13.7498H17.0834M9.58342 6.24984H17.0834M2.91675 6.6665L4.58341 7.9165L7.08341 4.1665M2.91675 14.1665L4.58341 15.4165L7.08341 11.6665" stroke="currentColor" stroke-linecap="square"/>,
  },
  context: {
    viewBox: "0 0 16 16",
    draw: () => <path d="M2 5 8 2l6 3-6 3Zm0 3 6 3 6-3M2 11l6 3 6-3" stroke="currentColor" />,
  },
  inbox: {
    viewBox: "0 0 16 16",
    draw: () => <path d="M2.5 5.5V13.5H13.5V5.5M2.5 5.5H1.5V2.5H14.5V5.5H13.5M2.5 5.5H13.5M6.5 7.5H9.5" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>,
  },
  problems: {
    viewBox: "0 0 16 16",
    draw: () => (
      <>
        <path d="M8.75 11.75H7.25V10.25H8.75V11.75Z" fill="currentColor"/>
        <path d="M8.75 9.25H7.25V4.25H8.75V9.25Z" fill="currentColor"/>
        <path fill-rule="evenodd" clip-rule="evenodd" d="M8 1C9.93286 1 11.684 1.7836 12.9502 3.0498C14.2164 4.31601 15 6.06714 15 8C15 11.866 11.866 15 8 15C6.06714 15 4.31601 14.2164 3.0498 12.9502C1.7836 11.684 1 9.93286 1 8C1 4.13401 4.13401 1 8 1ZM8 2C4.68629 2 2 4.68629 2 8C2 9.65699 2.67148 11.1559 3.75781 12.2422C4.84415 13.3285 6.34301 14 8 14C11.3137 14 14 11.3137 14 8C14 6.34301 13.3285 4.84415 12.2422 3.75781C11.1559 2.67148 9.65699 2 8 2Z" fill="currentColor"/>
      </>
    ),
  },
  changes: {
    viewBox: "0 0 16 16",
    draw: () => (
      <>
        <path d="M4.5 6.5H8M8 6.5H11.5M8 6.5V3M8 6.5V10" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>
        <path d="M4.5 12.5H11.5" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>
      </>
    ),
  },
  terminal: {
    viewBox: "0 0 16 16",
    draw: () => (
      <>
        <path d="M4.5 11.5L7.5 8.5L4.5 5.5M11.5 11.5H8.5" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>
        <path d="M1.5 14.25V1.75C1.5 1.61193 1.61193 1.5 1.75 1.5H14.25C14.3881 1.5 14.5 1.61193 14.5 1.75V14.25C14.5 14.3881 14.3881 14.5 14.25 14.5H1.75C1.61193 14.5 1.5 14.3881 1.5 14.25Z" stroke-linecap="round" stroke="currentColor"/>
      </>
    ),
  },
  search: {
    viewBox: "0 0 16 16",
    draw: () => (
      <>
        <path d="M11.5 7C11.5 9.48528 9.48528 11.5 7 11.5C4.51472 11.5 2.5 9.48528 2.5 7C2.5 4.51472 4.51472 2.5 7 2.5C9.48528 2.5 11.5 4.51472 11.5 7Z" stroke="currentColor"/>
        <path d="M13.5 13.5L10.5 10.5" stroke-linecap="round" stroke="currentColor"/>
      </>
    ),
  },
  settings: {
    viewBox: "0 0 16 16",
    draw: () => (
      <>
        <path d="M1.5 11V5L8 1L14.5 5V11L8 15L1.5 11Z" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>
        <path d="M10.5 8C10.5 9.38071 9.38071 10.5 8 10.5C6.61929 10.5 5.5 9.38071 5.5 8C5.5 6.61929 6.61929 5.5 8 5.5C9.38071 5.5 10.5 6.61929 10.5 8Z" stroke="currentColor"/>
      </>
    ),
  },
  chevron: {
    viewBox: "0 0 16 16",
    draw: () => (
      <>
        <g transform="rotate(180 8 8)">
        <path d="M4.5 9.5L8 6.5L11.5 9.5" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>
        </g>
      </>
    ),
  },
  "chevron-right": {
    viewBox: "0 0 16 16",
    draw: () => (
      <>
        <g transform="rotate(90 8 8)">
        <path d="M4.5 9.5L8 6.5L11.5 9.5" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>
        </g>
      </>
    ),
  },
  close: {
    viewBox: "0 0 16 16",
    draw: () => <path d="M4.5 11.5L8 8M8 8L11.5 4.5M8 8L4.5 4.5M8 8L11.5 11.5" stroke-linecap="round" stroke="currentColor"/>,
  },
  code: {
    viewBox: "0 0 16 16",
    draw: () => (
      <>
        <path d="M4.5 4.5L1.5 8L4.5 11.5M11.5 4.5L14.5 8L11.5 11.5" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>
        <path d="M6.5 13.5L9.5 2.5" stroke-linecap="round" stroke="currentColor"/>
      </>
    ),
  },
  check: {
    viewBox: "0 0 16 16",
    draw: () => <path d="M4.5 7.5L7 11.5L11.5 4.5" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>,
  },
  layout: {
    viewBox: "0 0 16 16",
    draw: () => (
      <>
        <path d="M14.5 13.5H1.5V2.5H14.5V13.5Z" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>
        <rect opacity="0.5" x="3" y="4" width="4" height="8" fill="currentColor"/>
        <rect opacity="0.5" x="9" y="4" width="4" height="8" fill="currentColor"/>
      </>
    ),
  },
  globe: {
    viewBox: "0 0 16 16",
    draw: () => (
      <>
        <path d="M14.5 8C14.5 11.5899 11.5899 14.5 8 14.5C4.41015 14.5 1.5 11.5899 1.5 8C1.5 4.41015 4.41015 1.5 8 1.5C11.5899 1.5 14.5 4.41015 14.5 8Z" stroke="currentColor"/>
        <path d="M1.5 8H14.5" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>
        <path d="M8 1.5C6.5 3 5.5 5.5 5.5 8C5.5 10.5 6.5 13 8 14.5C9.5 13 10.5 10.5 10.5 8C10.5 5.5 9.5 3 8 1.5Z" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>
      </>
    ),
  },
  branch: {
    viewBox: "0 0 16 16",
    draw: () => (
      <>
        <circle cx="5" cy="12" r="1.5" stroke="currentColor"/>
        <path d="M5.22983 10.4384V5.43842M6.55305 11.8019H8.83276C9.94392 11.8019 10.8421 10.8962 10.8327 9.78506L10.7966 5.50012" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>
        <circle cx="5" cy="4" r="1.5" stroke="currentColor"/>
        <circle cx="11" cy="4" r="1.5" stroke="currentColor"/>
      </>
    ),
  },
  file: {
    viewBox: "0 0 16 16",
    draw: () => <path d="M3.5 13.25V2.75C3.5 2.61193 3.61193 2.5 3.75 2.5H8.39645C8.46275 2.5 8.52634 2.52634 8.57322 2.57322L12.4268 6.42678C12.4737 6.47366 12.5 6.53725 12.5 6.60355V13.25C12.5 13.3881 12.3881 13.5 12.25 13.5H3.75C3.61193 13.5 3.5 13.3881 3.5 13.25Z" stroke-linecap="round" stroke="currentColor"/>,
  },
  stop: {
    viewBox: "0 0 16 16",
    draw: () => <path d="M13 3H3V13H13V3Z" fill="currentColor"/>,
  },
  "arrow-right": {
    viewBox: "0 0 16 16",
    draw: () => (
      <>
        <g transform="rotate(90 8 8)">
        <path d="M8 12.5V3.5M11.5 7L8 3.5L4.5 7" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>
        </g>
      </>
    ),
  },
  warning: {
    viewBox: "0 0 20 20",
    draw: () => <path d="M10 7.91667V11.6667M10 13.7417V13.75M10 2.5L1.875 16.25H18.125L10 2.5Z" stroke="currentColor" stroke-linecap="square"/>,
  },
  "circle-check": {
    viewBox: "0 0 16 16",
    draw: () => (
      <>
        <path d="M5 8L7.5 11L11 5.5" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>
        <path d="M14.5 8C14.5 11.5899 11.5899 14.5 8 14.5C4.41015 14.5 1.5 11.5899 1.5 8C1.5 4.41015 4.41015 1.5 8 1.5C11.5899 1.5 14.5 4.41015 14.5 8Z" stroke="currentColor"/>
      </>
    ),
  },
  panel: {
    viewBox: "0 0 20 20",
    draw: () => <path d="M7.86667 2H5.2H2V18H5.2H7.86667M7.86667 2H18V18H7.86667M7.86667 2V18" stroke="currentColor"/>,
  },
  info: {
    viewBox: "0 0 16 16",
    draw: () => (
      <>
        <g transform="translate(2 2)">
        <path d="M12 12H0V0H12V12ZM1 1V11H11V1H1ZM6.5791 4.81641V9.37207H5.5791V5.81641H4.46777V4.81641H6.5791ZM6.85645 2.62891V3.62891H5.30078V2.62891H6.85645Z" fill="currentColor"/>
        </g>
      </>
    ),
  },
  plus: {
    viewBox: "0 0 16 16",
    draw: () => <path d="M8 2.5V8M8 8V13.5M8 8H2.5M8 8H13.5" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>,
  },
  edit: {
    viewBox: "0 0 16 16",
    draw: () => <path d="M8.5 2.5H2.5V13.5H13.5V7.5M7.5 8.5V6.5L12.5 1.5L14.5 3.5L9.5 8.5H7.5Z" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>,
  },
  pin: {
    viewBox: "0 0 16 16",
    draw: () => <path d="M9.5 2.5L13.5 6.5M10.5 3.5L7.5 6.5H5.5L9.5 10.5V8.5L12.5 5.5M7.5 8.5L2.5 13.5" stroke-linecap="round" stroke-linejoin="round" stroke="currentColor"/>,
  },
  refresh: {
    viewBox: "0 0 20 20",
    draw: () => <path d="M16.25 7.5A6.5 6.5 0 1 0 16.5 11M16.25 3.5v4h-4" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>,
  },
  moon: {
    viewBox: "0 0 16 16",
    draw: () => <path d="M13.9 9.8A6 6 0 0 1 6.2 2.1a6 6 0 1 0 7.7 7.7Z" stroke="currentColor" />,
  },
  sun: {
    viewBox: "0 0 16 16",
    draw: () => (
      <>
        <circle cx="8" cy="8" r="3" stroke="currentColor" />
        <path d="M8 1.5v1m0 11v1m6.5-6.5h-1m-11 0h-1m11.1-4.6-.7.7m-7.8 7.8-.7.7m9.2 0-.7-.7m-7.8-7.8-.7-.7" stroke="currentColor" />
      </>
    ),
  },
  pause: {
    viewBox: "0 0 16 16",
    draw: () => <path d="M5.5 3v10m5-10v10" stroke="currentColor" />,
  },
}

const aliases = {
  project: "folder",
  fleet: "network",
  structure: "list",
  cockpit: "bot",
} as const

export type IconName = keyof typeof artwork | keyof typeof aliases

export interface IconProps extends Omit<ComponentProps<"svg">, "name"> {
  name: IconName
  size?: number
  label?: string
}

function isAlias(name: IconName): name is keyof typeof aliases {
  return Object.hasOwn(aliases, name)
}

export function Icon(props: IconProps) {
  const [local, attributes] = splitProps(props, ["name", "size", "label"])
  const asset = () => artwork[isAlias(local.name) ? aliases[local.name] : local.name]

  return (
    <svg
      data-kit="icon"
      viewBox={asset().viewBox}
      width={local.size ?? 16}
      height={local.size ?? 16}
      fill="none"
      stroke-linecap="round"
      stroke-linejoin="round"
      role={local.label ? "img" : undefined}
      aria-label={local.label}
      aria-hidden={local.label ? undefined : "true"}
      {...attributes}
    >
      {asset().draw()}
    </svg>
  )
}
