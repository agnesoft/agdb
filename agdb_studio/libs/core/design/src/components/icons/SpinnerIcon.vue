<script lang="ts" setup>
import { PhDuotoneSpinnerBall } from "@kalimahapps/vue-icons";
</script>

<template>
  <!-- Announced as busy; callers can name what is loading. -->
  <span class="spinner-icon" role="status" aria-label="Loading">
    <PhDuotoneSpinnerBall aria-hidden="true" />
  </span>
</template>

<style lang="less" scoped>
@keyframes spin {
  0% {
    transform: rotate(0deg);
  }
  100% {
    transform: rotate(360deg);
  }
}
.spinner-icon {
  display: inline-flex;
  justify-content: center;
  align-items: center;
}
.spinner-icon > svg {
  animation: spin 1.2s linear infinite;
}
</style>
