<script lang="ts" setup>
import { computed, provide, ref, useId } from "vue";
import QueryBuilder from "./QueryBuilder.vue";
import { type TAB, TABS } from "../../composables/types";

const props = defineProps<{ tabs?: readonly TAB[] }>();
const shownTabs = computed(() => props.tabs ?? TABS);

const activeTab = ref<TAB>(shownTabs.value[0] ?? TABS[0]);

const tabRefs = ref<HTMLElement[]>();

const handleKeydown = (event: KeyboardEvent) => {
  const tabList = shownTabs.value;
  const currentIndex = tabList.indexOf(activeTab.value);
  // Nothing to move between (no tabs, or the active one is not shown).
  if (currentIndex < 0) return;
  if (event.key === "ArrowRight") {
    const nextIndex = (currentIndex + 1) % tabList.length;

    /* v8 ignore next -- @preserve */
    activeTab.value = tabList[nextIndex] ?? activeTab.value;
    event.preventDefault();
    tabRefs.value?.[tabList.indexOf(activeTab.value)]?.focus();
  } else if (event.key === "ArrowLeft") {
    const prevIndex = (currentIndex - 1 + tabList.length) % tabList.length;

    /* v8 ignore next -- @preserve */
    activeTab.value = tabList[prevIndex] ?? activeTab.value;
    event.preventDefault();
    tabRefs.value?.[tabList.indexOf(activeTab.value)]?.focus();
  }
};

provide("activeTab", activeTab);

/** Where the builder puts its undo and redo buttons: the tab row, so they need no row of their own. */
const toolsElement = ref<HTMLElement>();
provide("builderToolsElement", toolsElement);

const baseId = useId();
const tabId = (tab: TAB) => `${baseId}-tab-${tab}`;
const panelId = `${baseId}-panel`;

/** What each tab runs, for screen readers and the tooltip. */
const TAB_DESCRIPTIONS: Record<TAB, string> = {
  exec: "Queries that read the database",
  exec_mut: "Queries that change the database",
  context: "Queries that load extra elements around the results",
};
</script>

<template>
  <div class="query-builder-tabs">
    <div class="tabs-row">
      <!-- Arrow keys only on the tabs: in a field below they move the caret. -->
      <div class="tabs" role="tablist" @keydown="handleKeydown">
        <button
          v-for="tab in shownTabs"
          :id="tabId(tab)"
          :key="tab"
          ref="tabRefs"
          class="button button-tab query-tab"
          :class="{ active: activeTab === tab, mutation: tab === 'exec_mut' }"
          type="button"
          role="tab"
          :title="TAB_DESCRIPTIONS[tab]"
          :aria-description="TAB_DESCRIPTIONS[tab]"
          :aria-controls="panelId"
          :aria-selected="activeTab === tab"
          :tabindex="activeTab === tab ? 0 : -1"
          @click="activeTab = tab"
        >
          {{ tab }}
        </button>
      </div>
      <div ref="toolsElement" class="tab-tools"></div>
    </div>
    <QueryBuilder
      :id="panelId"
      role="tabpanel"
      :aria-labelledby="tabId(activeTab)"
    />
  </div>
</template>

<style lang="less" scoped>
.tabs-row {
  display: flex;
  align-items: flex-end;
  gap: 0.5rem;
  margin-inline: 1.5rem;
}
.tabs {
  display: flex;
  flex: 1 1 auto;
  min-width: 0;
  gap: 0.5rem;
}
.tab-tools {
  display: flex;
  align-items: center;
  align-self: center;
  &:empty {
    display: none;
  }
}
.query-tab {
  &:last-of-type {
    margin-left: auto;
  }
}
</style>
