import { onMounted, onUnmounted, shallowRef } from "vue";
import {
  GRAPH_THEME_FALLBACK,
  readGraphTheme,
  type GraphTheme,
} from "../utils/graphStyle";

/**
 * Colours from the CSS theme, kept up to date with the theme (`data-theme`
 * on the document) and the print colours (a class while it prints).
 */
const useThemeColors = <T>(pick: (theme: GraphTheme) => T) => {
  const colors = shallowRef<T>(pick(GRAPH_THEME_FALLBACK));
  const read = () => {
    colors.value = pick(readGraphTheme(document.documentElement));
  };
  const themeChange = new MutationObserver(read);
  onMounted(() => {
    read();
    themeChange.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class", "data-theme"],
    });
  });
  onUnmounted(() => themeChange.disconnect());
  return colors;
};

/**
 * The graph's categorical palette, for controls outside the graph (e.g. row
 * swatches).
 */
export const useGraphPalette = () => useThemeColors((theme) => theme.palette);

/** The graph's gradient scales, each low to high, for legends and previews. */
export const useGraphRamps = () => useThemeColors((theme) => theme.ramps);
