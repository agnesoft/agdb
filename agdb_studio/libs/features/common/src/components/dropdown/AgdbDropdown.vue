<script lang="ts" setup>
import { vOnClickOutside } from "@vueuse/components";
import { nextTick, ref, useId } from "vue";
import DropdownContent from "./DropdownContent.vue";
// Fades: a slide would clip submenus (outside the box) while it runs.
import FadeTransition from "@agdb-studio/design/src/components/transitions/FadeTransition.vue";

const props = withDefaults(
  defineProps<{
    /** Accessible name of the trigger, e.g. "Actions for alice/main". */
    label?: string;
  }>(),
  { label: undefined },
);

const contentId = useId();
const opened = ref(false);
const buttonRef = ref<HTMLElement>();
const contentElement = ref<InstanceType<typeof DropdownContent>>();

const FOCUSABLE =
  "[role^=menuitem], button:not([disabled]), a[href], input:not([disabled]), [tabindex]:not([tabindex='-1'])";

/** Moves focus into the open content, onto its first item. */
const focusFirst = async () => {
  await nextTick();
  contentElement.value?.element?.querySelector<HTMLElement>(FOCUSABLE)?.focus();
};

const close = () => {
  // Closing from inside (a choice, Escape) returns focus to the trigger.
  const inside = contentElement.value?.element?.contains(
    document.activeElement,
  );
  opened.value = false;
  if (inside && buttonRef.value?.isConnected) buttonRef.value.focus();
};

const toggle = (event: MouseEvent) => {
  event.stopPropagation();
  opened.value = !opened.value;
  if (opened.value) void focusFirst();
};

const onTriggerKeydown = (event: KeyboardEvent) => {
  if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
  event.preventDefault();
  opened.value = true;
  void focusFirst();
};

const onContentKeydown = (event: KeyboardEvent) => {
  if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    close();
  } else if (event.key === "Tab") {
    opened.value = false;
  }
};
</script>

<template>
  <div class="agdb-dropdown">
    <button
      ref="buttonRef"
      type="button"
      class="trigger"
      title="Display menu"
      :aria-label="props.label"
      aria-haspopup="true"
      :aria-expanded="opened"
      :aria-controls="opened ? contentId : undefined"
      @click="toggle"
      @keydown="onTriggerKeydown"
    >
      <slot name="trigger"></slot>
    </button>
    <Teleport to="body">
      <FadeTransition>
        <DropdownContent
          :id="contentId"
          ref="contentElement"
          v-on-click-outside="close"
          :button-ref="buttonRef"
          :opened="opened"
          @close="close"
          @keydown="onContentKeydown"
        >
          <slot name="content"></slot>
        </DropdownContent>
      </FadeTransition>
    </Teleport>
  </div>
</template>

<style lang="less" scoped>
.trigger {
  background: none;
  border: none;
  cursor: pointer;
  padding: 0;
}
</style>
