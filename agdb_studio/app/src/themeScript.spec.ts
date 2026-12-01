import html from "../index.html?raw";
import { afterEach, describe, expect, it, vi } from "vitest";

/** The inline script in index.html that sets the theme before the page paints. */
const inlineScript = (): string => {
  const script = /<script>([\s\S]*?)<\/script>/.exec(html)?.[1];
  if (!script) throw new Error("index.html has no inline theme script");
  return script;
};

const mockSystem = (dark: boolean) => {
  vi.stubGlobal(
    "matchMedia",
    vi.fn(() => ({ matches: dark, addEventListener: vi.fn() })),
  );
};

describe("theme script in index.html", () => {
  afterEach(() => {
    localStorage.clear();
    vi.unstubAllGlobals();
    vi.resetModules();
  });

  const cases = [null, "light", "dark", "system", "unknown"].flatMap((stored) =>
    [true, false].map((systemDark) => ({ stored, systemDark })),
  );

  it("reads the key the app stores the choice under", async () => {
    const { THEME_STORAGE_KEY } =
      await import("@agdb-studio/profile/src/composables/theme");
    expect(inlineScript()).toContain(`"${THEME_STORAGE_KEY}"`);
  });

  it.each(cases)(
    "picks the theme the app does (stored $stored, system dark $systemDark)",
    async ({ stored, systemDark }) => {
      const { THEME_STORAGE_KEY } =
        await import("@agdb-studio/profile/src/composables/theme");
      if (stored) localStorage.setItem(THEME_STORAGE_KEY, stored);
      mockSystem(systemDark);

      new Function(inlineScript())();
      const early = document.documentElement.dataset.theme;

      vi.resetModules();
      const { useTheme } =
        await import("@agdb-studio/profile/src/composables/theme");
      expect(early).toBe(useTheme().theme.value);
    },
  );
});
