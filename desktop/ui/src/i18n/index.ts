import en from "./en.json" with { type: "json" };
import zh from "./zh-CN.json" with { type: "json" };

export type Locale = "en" | "zh-CN";
export type MessageKey = keyof typeof en;
type ParamValue = string | number | boolean;
type Params = Readonly<Record<string, ParamValue>>;
type PositionalParams = readonly (ParamValue | null | undefined)[];
export type Translator = (key: string, args?: PositionalParams) => string;

const catalogs = { en, "zh-CN": zh } satisfies Record<Locale, Record<MessageKey, string>>;

export function resolveLocale(
  explicit?: string | null, envLocale?: string | null, systemLocale?: string | null,
): Locale {
  for (const candidate of [explicit, envLocale, systemLocale]) {
    const language = candidate?.trim().toLowerCase().split(/[-_.@]/, 1)[0];
    if (language === "zh") return "zh-CN";
    if (language === "en" || language === "c" || language === "posix") return "en";
  }
  return "en";
}

export function createTranslator(initialLocale: Locale) {
  let current = { locale: initialLocale, messages: catalogs[initialLocale] };
  return {
    get locale() { return current.locale; },
    setLocale(locale: Locale) {
      current = { locale, messages: catalogs[locale] };
    },
    t(key: MessageKey, params: Params | PositionalParams = {}) {
      if (Array.isArray(params)) {
        const mapped = new Map<string, string>();
        let nextIndex = 0;
        return current.messages[key].replace(/\{([A-Za-z_]\w*)\}/g, (placeholder, name: string) => {
          if (mapped.has(name)) return mapped.get(name)!;
          const value = params[nextIndex++];
          if (value == null) return placeholder;
          const rendered = String(value);
          mapped.set(name, rendered);
          return rendered;
        });
      }
      const record = params as Params;
      return current.messages[key].replace(/\{([A-Za-z_]\w*)\}/g, (placeholder, name: string) =>
        Object.hasOwn(record, name) ? String(record[name]) : placeholder);
    },
  };
}
