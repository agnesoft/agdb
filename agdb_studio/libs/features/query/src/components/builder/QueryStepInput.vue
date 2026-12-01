<script lang="ts" setup>
import { computed, inject, ref, useId, type Ref } from "vue";
import { getQueryStepLabel, queryApiMock } from "../../mock/queryApiMock";
import type { QueryStep, QueryType, TAB } from "../../composables/types";
import QueryHinter from "./QueryHinter.vue";
import FadeTransition from "@agdb-studio/design/src/components/transitions/FadeTransition.vue";
import { vOnClickOutside } from "@vueuse/components";

const props = defineProps<{
  prevStep?: QueryStep;
}>();

const content = ref("");
const contentInput = ref<HTMLElement | null>(null);

const updateContent = () => {
  /* v8 ignore next -- @preserve */
  content.value =
    contentInput.value?.innerText.trim().replace(/[^\w]/g, "") ?? "";
  // The list changed: start from its first hint.
  activeHintIndex.value = 0;
};

const onKeyDown = (event: KeyboardEvent) => {
  // Ctrl/Cmd+Enter runs the query: left to the builder.
  if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) return;
  // With nothing typed, undo and redo are the builder's.
  if (
    (event.ctrlKey || event.metaKey) &&
    ["z", "y"].includes(event.key.toLowerCase()) &&
    !content.value
  ) {
    return;
  }
  if (event.key === "Enter") {
    event.preventDefault();
    event.stopPropagation();
    const activeHint = hints.value[activeHintIndex.value];
    if (!activeHint) return;
    confirmStep(activeHint.type);
  } else if (event.key === "Escape") {
    // A second Escape (nothing typed, no list) is left to the page.
    if (!content.value && !displayHints.value) return;
    event.preventDefault();
    event.stopPropagation();
    resetInput();
    onFocus(false);
  } else if (event.key === "Tab") {
    onFocus(false);
  } else if (event.key === "Backspace" && !content.value) {
    // Nothing left to delete here: remove the step before the input.
    if (!props.prevStep) return;
    event.preventDefault();
    event.stopPropagation();
    emit("remove-last-step");
  } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    event.preventDefault();
    event.stopPropagation();
    // Reopens the list closed with Escape.
    onFocus(true);
    const count = hints.value.length;
    if (!count) return;
    const offset = event.key === "ArrowDown" ? 1 : -1;
    activeHintIndex.value = (activeHintIndex.value + offset + count) % count;
  } else {
    // Typing, and the caret keys, stay in the input.
    event.stopPropagation();
  }
};

const tab = inject<Ref<TAB>>("activeTab");

const prevStepType = computed(() => {
  return (
    props.prevStep?.type ?? (tab?.value === "exec_mut" ? "exec_mut" : "exec")
  );
});

const followers = computed<QueryType[]>(() => {
  return (
    /* v8 ignore next */
    queryApiMock[prevStepType.value]?.followers.filter((f): f is QueryType =>
      Object.keys(queryApiMock).includes(f),
    ) ?? []
  );
});

const hints = computed(() => {
  return followers.value
    .map((type) => ({
      type,
      label: getQueryStepLabel(type),
    }))
    .filter((hint) =>
      content.value.length === 0
        ? true
        : hint.label.toLowerCase().startsWith(content.value.toLowerCase()),
    );
});

const emit = defineEmits<{
  (e: "confirm-step", stepType: QueryType): void;
  (e: "remove-last-step"): void;
}>();

const confirmStep = (stepType: QueryType) => {
  emit("confirm-step", stepType);
  const requiresArguments = !!queryApiMock[stepType]?.arguments;

  resetInput();
  if (!requiresArguments) {
    contentInput.value?.focus();
  } else {
    onFocus(false);
  }
};

const activeHintIndex = ref(0);

const resetInput = () => {
  content.value = "";
  activeHintIndex.value = 0;
  /* v8 ignore else -- @preserve */
  if (contentInput.value) {
    contentInput.value.innerText = "";
  }
};

const hasFocus = ref(false);
const listId = useId();
const displayHints = computed(() => {
  return hints.value.length > 0 && hasFocus.value;
});

const onFocus = (focus: boolean) => {
  hasFocus.value = focus;
};

defineExpose({
  focus: () => contentInput.value?.focus(),
});
</script>

<template>
  <div
    v-on-click-outside="() => onFocus(false)"
    class="query-step-input"
    @focusin="onFocus(true)"
  >
    <div v-if="followers.length > 0">
      <div
        ref="contentInput"
        class="step-input"
        contenteditable="true"
        role="combobox"
        aria-label="Next query step"
        aria-multiline="false"
        spellcheck="false"
        aria-autocomplete="list"
        aria-haspopup="listbox"
        :aria-controls="listId"
        :aria-expanded="displayHints"
        :aria-activedescendant="
          displayHints ? `${listId}-option-${activeHintIndex}` : undefined
        "
        aria-keyshortcuts="Control+Enter Meta+Enter"
        :aria-description="
          prevStep
            ? 'Type to choose the next step. Backspace removes the previous step, Ctrl+Enter runs the query.'
            : 'Type to choose the first step. Ctrl+Enter runs the query.'
        "
        @input.stop="updateContent"
        @keydown="onKeyDown"
      ></div>
      <FadeTransition>
        <QueryHinter
          v-if="displayHints"
          :list-id="listId"
          :hints="hints"
          :active-index="activeHintIndex"
          @select-hint="confirmStep"
        />
      </FadeTransition>
    </div>
  </div>
</template>

<style lang="less" scoped>
.query-step-input {
  position: relative;
  display: inline-block;
  // Only as wide as the typed text, so whatever follows it (e.g. the clear button) stays next to it.
  min-width: 0.5rem;
  transition: min-width 0.15s ease;
  // Room to type while focused; collapses again when idle so there is no gap after the steps.
  &:focus-within {
    min-width: 8rem;
  }
}
</style>
