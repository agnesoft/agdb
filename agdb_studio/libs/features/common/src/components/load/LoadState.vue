<script lang="ts" setup>
import SpinnerIcon from "@agdb-studio/design/src/components/icons/SpinnerIcon.vue";

/**
 * What a page shows while its data loads: a spinner the first time, an
 * error with a retry when it fails, and otherwise the content, dimmed while
 * it is refreshed (so it does not jump away).
 */
defineProps<{
  loading: boolean;
  loaded: boolean;
  failed: boolean;
  /** What is loaded, e.g. "databases". */
  what: string;
}>();

const emit = defineEmits<{ retry: [] }>();
</script>

<template>
  <div class="load-state" :aria-busy="loading ? 'true' : undefined">
    <div
      v-if="failed && !loading"
      class="callout callout-error load-error"
      role="alert"
      data-testid="load-error"
    >
      <span>
        {{
          loaded
            ? `Could not refresh the ${what}.`
            : `Could not load the ${what}.`
        }}
      </span>
      <button
        type="button"
        class="button button-bordered"
        data-testid="load-retry"
        @click="emit('retry')"
      >
        Retry
      </button>
    </div>
    <SpinnerIcon
      v-if="loading && !loaded"
      :aria-label="`Loading the ${what}`"
    />
    <div v-if="loaded" class="load-content" :class="{ refreshing: loading }">
      <slot></slot>
    </div>
  </div>
</template>

<style lang="less" scoped>
.load-error {
  display: flex;
  align-items: center;
  justify-content: center;
  flex-wrap: wrap;
  gap: 0.75rem;
  margin: 1rem auto;
  padding: 0.5rem 1rem;
  max-width: 40rem;
}
.load-content {
  transition: opacity 0.2s ease;
  &.refreshing {
    opacity: 0.6;
    pointer-events: none;
  }
}
</style>
