<script lang="ts" setup>
import { computed } from "vue";
import { RouterLink } from "vue-router";
import { useAdmin } from "@agdb-studio/profile/src/composables/admin";

const { isAdminView } = useAdmin();
const home = computed(() => (isAdminView.value ? "/admin" : "/"));
</script>

<template>
  <div class="not-found">
    <h1>404</h1>
    <p>Page not found</p>
    <p class="hint">
      The address may be mistyped, or the page was moved.
      <RouterLink :to="home" data-testid="not-found-home"
        >Go to the start page</RouterLink
      >
    </p>
  </div>
</template>

<style lang="less" scoped>
.not-found {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  height: calc(100vh - 10rem);
  min-height: 10rem;
  h1 {
    font-size: 6rem;
    margin: 0;
    border-bottom: 2px solid var(--color-border);
  }

  p {
    font-size: 1.5rem;
    margin: 1rem;
  }
  .hint {
    font-size: 1rem;
    margin: 0;
    text-align: center;
  }
}
</style>
