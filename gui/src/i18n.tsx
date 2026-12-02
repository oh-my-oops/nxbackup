import {
  createContext,
  useCallback,
  useContext,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { vi } from "./locales/vi";
import { en } from "./locales/en";

export type Lang = "vi" | "en";

/// Two languages and under 100 strings, so a flat dictionary is enough — not
/// worth pulling in react-i18next and its whole plural/namespace machinery.
const DICTIONARIES: Record<Lang, Record<string, string>> = { vi, en };

const STORAGE_KEY = "nxbackup.lang";

function initialLang(): Lang {
  const saved = localStorage.getItem(STORAGE_KEY);
  if (saved === "vi" || saved === "en") return saved;
  // Do not guess from navigator.language: the system locale here is en_US
  // while the user speaks Vietnamese.
  return "vi";
}

type Params = Record<string, string | number>;

interface I18nValue {
  lang: Lang;
  setLang: (lang: Lang) => void;
  t: (key: string, params?: Params, fallback?: string) => string;
  formatTime: (iso: string) => string;
  formatDuration: (seconds: number) => string;
  formatNumber: (value: number) => string;
}

const I18nContext = createContext<I18nValue | null>(null);

export function I18nProvider({ children }: { children: ReactNode }) {
  const [lang, setLangState] = useState<Lang>(initialLang);

  const setLang = useCallback((next: Lang) => {
    localStorage.setItem(STORAGE_KEY, next);
    setLangState(next);
  }, []);

  const value = useMemo<I18nValue>(() => {
    const locale = lang === "vi" ? "vi-VN" : "en-US";

    const t = (key: string, params?: Params, fallback?: string) => {
      // With no translation, fall back to the caller's fallback (a daemon-
      // supplied label, always Vietnamese), then to vi, then to the key itself,
      // so an untranslated string is still readable rather than blank.
      const template = DICTIONARIES[lang][key] ?? fallback ?? vi[key] ?? key;
      if (!params) return template;
      return template.replace(/\{(\w+)\}/g, (match, name) =>
        name in params ? String(params[name]) : match,
      );
    };

    return {
      lang,
      setLang,
      t,
      formatTime: (iso: string) =>
        new Date(iso).toLocaleString(locale, {
          day: "2-digit",
          month: "2-digit",
          year: "numeric",
          hour: "2-digit",
          minute: "2-digit",
        }),
      formatDuration: (seconds: number) => {
        if (seconds < 60) return t("unit.seconds", { n: Math.round(seconds) });
        const minutes = Math.floor(seconds / 60);
        if (minutes < 60) return t("unit.minutes", { n: minutes });
        const hours = Math.floor(minutes / 60);
        return t("unit.hoursMinutes", { h: hours, m: minutes % 60 });
      },
      formatNumber: (value: number) => value.toLocaleString(locale),
    } as I18nValue;
  }, [lang, setLang]);

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

export function useI18n(): I18nValue {
  const value = useContext(I18nContext);
  if (!value) throw new Error("useI18n phải dùng bên trong I18nProvider");
  return value;
}
