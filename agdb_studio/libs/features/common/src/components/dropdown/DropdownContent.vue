<script lang="ts" setup>
import { nextTick, onBeforeUnmount, ref, watch } from "vue";

const props = defineProps({
  opened: { type: Boolean, required: true },
  buttonRef: { type: HTMLElement, required: false, default: null },
});

defineEmits(["close"]);

const contentRef = ref<HTMLElement>();
const position = ref<{ left: string; top: string }>();

/** Gap between the trigger and the content, in pixels. */
const GAP = 2;

/**
 * Places the content under the trigger, in viewport coordinates (the content
 * is fixed), above it when there is no room below, and inside the viewport.
 * When it fits on neither side it is moved up just enough to fit, even over
 * the trigger: a fixed element out of the viewport cannot be scrolled to.
 */
const updatePosition = () => {
  if (!props.buttonRef || !contentRef.value) return;
  const trigger = props.buttonRef.getBoundingClientRect();
  const { width, height } = contentRef.value.getBoundingClientRect();
  const viewportWidth =
    document.documentElement.clientWidth || window.innerWidth;
  const viewportHeight = window.innerHeight;

  const left = Math.max(0, Math.min(trigger.left, viewportWidth - width));
  const below = trigger.bottom + GAP;
  const above = trigger.top - GAP - height;
  const fitsBelow = below + height <= viewportHeight;
  const top =
    fitsBelow || above < 0
      ? Math.max(0, Math.min(below, viewportHeight - height))
      : above;
  position.value = { left: `${left}px`, top: `${top}px` };
};

const listen = (on: boolean) => {
  const method = on ? "addEventListener" : "removeEventListener";
  // Capture: scrolling any container moves the trigger.
  window[method]("scroll", updatePosition, true);
  window[method]("resize", updatePosition);
};

watch(
  () => props.opened,
  async (opened) => {
    listen(opened);
    if (!opened) {
      position.value = undefined;
      return;
    }
    await nextTick();
    updatePosition();
  },
  { immediate: true },
);

onBeforeUnmount(() => listen(false));

defineExpose({
  get element() {
    return contentRef.value;
  },
});
</script>

<template>
  <div
    v-if="opened"
    ref="contentRef"
    class="content"
    :class="{ measuring: !position }"
    :style="position"
    @click="$emit('close')"
  >
    <slot></slot>
  </div>
</template>
<style lang="less" scoped>
.content {
  position: fixed;
  z-index: var(--z-index-dropdown);
  // Measured before it is placed: hidden, so it does not flash at 0,0.
  &.measuring {
    visibility: hidden;
    top: 0;
    left: 0;
  }
}
</style>
