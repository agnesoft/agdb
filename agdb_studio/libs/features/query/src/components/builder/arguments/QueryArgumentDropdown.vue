<script lang="ts" setup>
import { computed, nextTick, ref } from "vue";
import { vOnClickOutside } from "@vueuse/components";

const buttonRef = ref<HTMLButtonElement | null>(null);
const listRef = ref<HTMLElement | null>(null);

/** The option buttons in the order shown (template refs in v-for are not ordered). */
const optionElements = () =>
  Array.from(
    listRef.value?.querySelectorAll<HTMLElement>("[role=option]") ?? [],
  );

const props = withDefaults(
  defineProps<{
    options: readonly string[];
    modelValue?: string;
    shortcuts?: Record<string, string>;
    /** Accessible name of the trigger, e.g. the argument it sets. */
    label?: string;
  }>(),
  {
    modelValue: "",
    shortcuts: () => ({}),
    label: undefined,
  },
);

const emit = defineEmits<{
  (e: "update:modelValue", value: string): void;
}>();

const isOpen = ref(false);

const hasShortcuts = computed(() =>
  props.options.some((option) => props.shortcuts[option] != null),
);

const closedLabel = computed(() => {
  if (!props.modelValue) return "";
  return props.shortcuts[props.modelValue] ?? props.modelValue;
});

const focusOption = (index: number) => {
  const count = props.options.length;
  if (count === 0) return;
  optionElements()[(index + count) % count]?.focus();
};

const focusedIndex = () =>
  optionElements().findIndex((el) => el === document.activeElement);

/** Opens the list with focus on `index`, or on the selected option. */
const open = async (index?: number) => {
  isOpen.value = true;
  await nextTick();
  const selected = props.options.indexOf(props.modelValue);
  focusOption(index ?? Math.max(selected, 0));
};

const toggle = () => {
  if (isOpen.value) close();
  else void open();
};

const close = () => {
  isOpen.value = false;
};

const closeAndFocusTrigger = () => {
  close();
  buttonRef.value?.focus();
};

const selectOption = (option: string) => {
  emit("update:modelValue", option);
  closeAndFocusTrigger();
};

/** Escape closes only the open list, not the editor around it. */
const onEscape = (event: KeyboardEvent) => {
  if (!isOpen.value) return;
  event.preventDefault();
  event.stopPropagation();
  closeAndFocusTrigger();
};

const onTriggerKeydown = (event: KeyboardEvent) => {
  if (isOpen.value) return;
  if (event.key === "ArrowDown") {
    event.preventDefault();
    void open();
  } else if (event.key === "ArrowUp") {
    event.preventDefault();
    void open(props.options.length - 1);
  }
};

/** Moves to the next option starting with `key`, after the focused one. */
const typeAhead = (key: string) => {
  const start = focusedIndex();
  const count = props.options.length;
  for (let step = 1; step <= count; step++) {
    const index = (start + step) % count;
    // Always set, as index stays within the options.
    const option = props.options[index] ?? "";
    const names = [props.shortcuts[option] ?? "", option];
    if (names.some((name) => name.toLowerCase().startsWith(key))) {
      focusOption(index);
      return;
    }
  }
};

const onListKeydown = (event: KeyboardEvent) => {
  const moves: Record<string, () => number> = {
    ArrowDown: () => focusedIndex() + 1,
    ArrowUp: () => focusedIndex() - 1,
    Home: () => 0,
    End: () => props.options.length - 1,
  };
  const move = moves[event.key];
  if (move) {
    event.preventDefault();
    focusOption(move());
  } else if (event.key === "Tab") {
    close();
  } else if (event.key.length === 1 && /\S/.test(event.key)) {
    typeAhead(event.key.toLowerCase());
  }
};

defineExpose({
  focus: () => {
    buttonRef.value?.focus();
  },
});
</script>

<template>
  <div v-on-click-outside="close" class="arg-dropdown" @keydown.esc="onEscape">
    <button
      ref="buttonRef"
      type="button"
      class="arg-select arg-select-trigger"
      :aria-label="label ? `${label}: ${closedLabel}` : undefined"
      :aria-expanded="isOpen"
      aria-haspopup="listbox"
      @click="toggle"
      @keydown="onTriggerKeydown"
    >
      <span class="arg-select-label">{{ closedLabel }}</span>
      <span class="arg-select-arrow" aria-hidden="true">▾</span>
    </button>

    <div
      v-if="isOpen"
      ref="listRef"
      class="arg-options"
      role="listbox"
      :aria-label="label"
      @keydown="onListKeydown"
    >
      <button
        v-for="opt in options"
        :key="opt"
        type="button"
        tabindex="-1"
        class="arg-option"
        :class="{ 'arg-option-selected': opt === modelValue }"
        role="option"
        :aria-selected="opt === modelValue"
        @click="selectOption(opt)"
      >
        <template v-if="hasShortcuts">
          <span class="arg-option-shortcut">{{ shortcuts[opt] ?? opt }}</span>
          <span class="arg-option-full">{{ opt }}</span>
        </template>
        <template v-else>
          <span class="arg-option-full">{{ opt }}</span>
        </template>
      </button>
    </div>
  </div>
</template>

<style lang="less" scoped>
.arg-dropdown {
  position: relative;
}

.arg-select {
  font-size: 0.75rem;
  padding: 0.15rem 0.3rem;
  border: 1px solid var(--color-border);
  border-radius: 0.2rem;
  background-color: var(--color-background);
  color: var(--color-text);
  cursor: pointer;
}

.arg-select-trigger {
  display: inline-flex;
  align-items: center;
  justify-content: space-between;
  gap: 0.5rem;
  text-align: left;
}

.arg-select-label {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.arg-select-arrow {
  font-size: 0.65rem;
}

.arg-options {
  position: absolute;
  top: calc(100% + 0.15rem);
  left: 0;
  z-index: var(--z-index-dropdown);
  min-width: 100%;
  overflow: auto;
  padding: 0.15rem;
  border: 1px solid var(--color-border);
  border-radius: 0.2rem;
  background-color: var(--color-background);
  box-shadow: 0 0.25rem 0.75rem var(--shadow-color);
}

.arg-option {
  display: grid;
  grid-template-columns: 2rem 1fr;
  align-items: center;
  gap: 0.5rem;
  border: 0;
  border-radius: 0.2rem;
  background: transparent;
  color: var(--color-text);
  text-align: left;
  padding: 0.2rem 0.3rem;
  font-size: 0.75rem;
  cursor: pointer;
}

.arg-option:hover,
.arg-option:focus-visible,
.arg-option-selected {
  background-color: var(--color-background-mute);
}

.arg-option-selected {
  color: var(--color-heading);
  border-color: var(--color-border-hover);
}

.arg-option-shortcut {
  opacity: 0.85;
}
</style>
