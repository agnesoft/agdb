<script lang="ts" setup>
import { computed, inject, nextTick, ref, type Ref } from "vue";
import { vOnClickOutside } from "@vueuse/components";
import { ClCloseMd } from "@kalimahapps/vue-icons";
import type { QueryStep, TAB } from "../../composables/types";
import { useQueryStore } from "../../composables/queryStore";
import { getQueryStepLabel, queryApiMock } from "../../mock/queryApiMock";
import QueryArgument from "./arguments/QueryArgument.vue";
import QueryArgumentDisplay from "./arguments/QueryArgumentDisplay.vue";

/* v8 ignore next -- @preserve */
const queryStore = useQueryStore();

const props = defineProps<{
  step: QueryStep;
}>();
const emit = defineEmits<{
  /** The step was removed, or its new arguments were filled in: focus moves on. */
  (e: "done"): void;
}>();
const queryId = inject<Ref<string>>("queryId");
const tab = inject<Ref<TAB>>("activeTab");

const stepDef = computed(() => queryApiMock[props.step.type]);
const stepArguments = computed(() => stepDef.value?.arguments ?? null);
const stepLabel = computed(() => getQueryStepLabel(props.step.type));
// Start in edit mode automatically when the step has no args yet (newly added).
const isEditingArgs = ref(!props.step.args?.length);
// A new step's arguments are filled in on the way to the next step.
let justAdded = isEditingArgs.value;

const labelElement = ref<HTMLElement>();

const removeStep = () => {
  if (!queryId?.value || !tab?.value) return;
  queryStore.deleteQueryStep(queryId.value, tab.value, props.step.id);
  emit("done");
};
const closeEditing = () => {
  /* v8 ignore next -- @preserve */
  isEditingArgs.value = false;
};

/** Closes the editor from the keyboard: back to the step, or on to the next one. */
const finishEditing = async () => {
  closeEditing();
  if (justAdded) {
    justAdded = false;
    emit("done");
    return;
  }
  await nextTick();
  labelElement.value?.focus();
};

const onLabelKeydown = (event: KeyboardEvent) => {
  // Ctrl/Cmd+Enter runs the query: left to the builder.
  if (event.target !== labelElement.value || event.ctrlKey || event.metaKey) {
    return;
  }
  if (event.key === "Delete" || event.key === "Backspace") {
    event.preventDefault();
    removeStep();
  } else if (
    (event.key === "Enter" || event.key === " ") &&
    stepArguments.value
  ) {
    event.preventDefault();
    justAdded = false;
    isEditingArgs.value = true;
  }
};

/** Escape, or Enter in a value field, closes the editor; Enter on a button is a click. */
const onEditorKeydown = (event: KeyboardEvent) => {
  if (event.ctrlKey || event.metaKey) return;
  const enterInField =
    event.key === "Enter" && event.target instanceof HTMLInputElement;
  if (event.key !== "Escape" && !enterInField) return;
  // An open option list closes first (it handles its own Escape).
  if (event.defaultPrevented) return;
  event.preventDefault();
  event.stopPropagation();
  void finishEditing();
};

const labelDescription = computed(() =>
  stepArguments.value
    ? "Enter edits the arguments, Delete removes the step."
    : "Delete removes the step.",
);
</script>

<template>
  <div class="query-step" data-testid="query-step">
    <div class="controls">
      <button
        type="button"
        class="button button-danger remove-step-button"
        title="Remove step"
        :aria-label="`Remove step ${stepLabel}`"
        tabindex="-1"
        @click="removeStep"
      >
        <ClCloseMd class="remove-query-icon" aria-hidden="true" />
      </button>
    </div>
    <!-- The editor is next to the step, not in it: no controls inside a button. -->
    <div v-on-click-outside="closeEditing" class="step-body">
      <div
        ref="labelElement"
        class="label"
        :class="{ invalid: step.invalid }"
        tabindex="0"
        role="button"
        :aria-label="`Step ${stepLabel}${step.invalid ? ', invalid here' : ''}`"
        :aria-description="labelDescription"
        :aria-expanded="stepArguments ? isEditingArgs : undefined"
        :aria-invalid="step.invalid ? 'true' : undefined"
        @keydown="onLabelKeydown"
      >
        <span>{{ stepLabel }}</span>
        <QueryArgumentDisplay
          v-if="stepArguments"
          :arguments="stepArguments"
          :step="step"
          class="arg-display-trigger"
          @click="isEditingArgs = true"
        />
      </div>
      <div
        v-if="stepArguments && isEditingArgs"
        class="arg-editor-popup"
        role="group"
        :aria-label="`Arguments of ${stepLabel}`"
        @keydown="onEditorKeydown"
      >
        <QueryArgument
          :arguments="stepArguments"
          :step="step"
          :auto-focus="true"
        />
      </div>
    </div>
  </div>
</template>

<style lang="less" scoped>
.query-step {
  display: inline-block;
  position: relative;
  &:hover .controls,
  &:focus-within .controls {
    z-index: 10;
    visibility: visible;
    opacity: 1;
  }
}
.step-body {
  position: relative;
  display: inline-block;
}
.label {
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 0.25rem;
  font-weight: 500;
  color: var(--color-text);
  padding: 0rem 0.5rem;
  background-color: var(--color-background-soft);
  border: 1px solid var(--color-border);
  border-radius: 0.25rem;
  box-shadow: 0 1px 2px var(--shadow-color);
  transition: border-color 0.2s ease;
  &.invalid {
    border-color: var(--error-color);
  }
  &:focus-visible {
    outline: 2px solid var(--focus-color, var(--color-text));
    outline-offset: 1px;
  }
}

.controls {
  position: absolute;
  top: -1rem;
  right: -0.6rem;
  visibility: hidden;
  z-index: -1;
  transition: opacity 0.2s ease;
  opacity: 0;
}
.remove-step-button {
  padding: 0.2rem;
  display: flex;
  align-items: center;
  justify-content: center;
}

.arg-display-trigger {
  cursor: pointer;

  &:hover {
    color: var(--color-text);
  }
}

.arg-editor-popup {
  position: absolute;
  top: calc(100% + 0.25rem);
  left: 0;
  z-index: var(--z-index-dropdown);
  padding: 0.2rem;
  border: 1px solid var(--color-border);
  border-radius: 0.25rem;
  background-color: var(--color-background);
  box-shadow: 0 0.25rem 0.75rem var(--shadow-color);
}
</style>
