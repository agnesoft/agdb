<script setup lang="ts">
import type { ContentNavigationItem } from "@nuxt/content";
import { useRoute } from "vue-router";

const navigation = inject<Ref<ContentNavigationItem[]>>("navigation");

const route = useRoute();
// Determine top-most folder from current path (e.g., "/docs/guides/..." -> "docs")
/* v8 ignore next -- @preserve */
const top = computed(() => route.path.split("/")[1] || "");

const filteredNavigation = computed<ContentNavigationItem[]>(() => {
  const items: ContentNavigationItem[] = navigation?.value ?? [];
  const topPath = `/${top.value}`;
  const section = items.find((i) => i.path === topPath);
  return section?.children ?? [];
});
</script>

<template>
  <UContainer>
    <UPage>
      <template #left>
        <UPageAside>
          <UContentNavigation highlight :navigation="filteredNavigation" />
        </UPageAside>
      </template>

      <slot />
    </UPage>
  </UContainer>
</template>
