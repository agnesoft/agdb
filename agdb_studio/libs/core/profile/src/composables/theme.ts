import { computed, ref } from "vue";

/** What the user chose: a fixed theme, or the one of the operating system. */
export type ThemePreference = "system" | "light" | "dark";
export type Theme = "light" | "dark";

/** Also read by the script in `index.html` that sets the theme before load. */
export const THEME_STORAGE_KEY = "studio_theme";

export const THEME_PREFERENCES: readonly ThemePreference[] = [
  "system",
  "light",
  "dark",
];

/** Storage can be blocked (e.g. some embedded browsers): the theme still works. */
const readPreference = (): ThemePreference => {
  try {
    const stored = localStorage.getItem(THEME_STORAGE_KEY);
    return THEME_PREFERENCES.find((p) => p === stored) ?? "system";
  } catch {
    return "system";
  }
};

const storePreference = (value: ThemePreference): void => {
  try {
    if (value === "system") localStorage.removeItem(THEME_STORAGE_KEY);
    else localStorage.setItem(THEME_STORAGE_KEY, value);
  } catch {
    // Not remembered: it applies until the page is reloaded.
  }
};

const darkQuery = (): MediaQueryList | undefined =>
  window.matchMedia?.("(prefers-color-scheme: dark)");

const preference = ref<ThemePreference>(readPreference());
const systemDark = ref(darkQuery()?.matches ?? false);

const theme = computed<Theme>(() => {
  if (preference.value !== "system") return preference.value;
  return systemDark.value ? "dark" : "light";
});

/** The colours follow `data-theme` on the document (see base.css). */
const applyTheme = (): void => {
  document.documentElement.dataset.theme = theme.value;
};

const setThemePreference = (value: ThemePreference): void => {
  preference.value = value;
  storePreference(value);
  applyTheme();
};

let listening = false;

/** Applies the theme and follows changes of the system theme. */
const initTheme = (): void => {
  applyTheme();
  if (listening) return;
  listening = true;
  darkQuery()?.addEventListener?.("change", (event) => {
    systemDark.value = event.matches;
    applyTheme();
  });
};

export const useTheme = () => ({
  preference,
  theme,
  setThemePreference,
  initTheme,
});
