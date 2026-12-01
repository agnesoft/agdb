<script lang="ts" setup>
import { onMounted, ref, type PropType } from "vue";
import { useContentInputs } from "../../composables/content/inputs";
import FadeTransition from "@agdb-studio/design/src/components/transitions/FadeTransition.vue";
import type { Content } from "../../composables/content/types";

const props = defineProps({
  content: { type: Array as PropType<Content[]>, required: true },
  contentKey: { type: Symbol, required: true },
});

const { getContentInputs, setInputValue, getInputValue } = useContentInputs();
const inputs = getContentInputs(props.contentKey) ?? new Map();

const autofocusElement = ref();

onMounted(() => {
  autofocusElement.value?.focus();
});

const getInputKey = (key: string) => {
  return `${props.contentKey.toString()}-${key}`;
};

/** Ties a field to its error, so screen readers read both together. */
const errorId = (key: string) => `${getInputKey(key)}-error`;
</script>

<template>
  <div class="agdb-content">
    <div v-for="(part, index) in content" :key="index">
      <p v-if="part.paragraph?.length">
        <span
          v-for="(text, index2) in part.paragraph"
          :key="index2"
          :style="text.style"
          :class="text.className"
        >
          {{ text.text }}
        </span>
      </p>
      <div v-if="part.table" class="table-wrapper">
        <table class="content-table">
          <thead>
            <tr>
              <th v-for="header in part.table.headers" :key="header">
                {{ header }}
              </th>
              <th v-if="part.table.rowActions?.length"></th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="(row, rowIndex) in part.table.rows" :key="rowIndex">
              <td
                v-for="(cell, cellIndex) in row"
                :key="cellIndex"
                :class="part.table.columnClasses?.[cellIndex]"
              >
                {{ cell }}
              </td>
              <td v-if="part.table.rowActions?.length" class="row-actions">
                <button
                  v-for="action in part.table.rowActions"
                  :key="action.label"
                  type="button"
                  class="button button-small"
                  :class="action.className"
                  :title="action.label"
                  :aria-label="action.label"
                  @click="action.onClick(rowIndex)"
                >
                  <component
                    :is="action.icon"
                    v-if="action.icon"
                    aria-hidden="true"
                  />
                  <template v-else>{{ action.label }}</template>
                </button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div v-if="part.input && part.input.type === 'checkbox'">
        <input
          :id="getInputKey(part.input.key)"
          class="checkbox"
          :type="part.input.type"
          :checked="getInputValue(props.contentKey, part.input.key)"
          @change="
            (event: Event) => {
              setInputValue(
                props.contentKey,
                part.input?.key,
                (event.target as HTMLInputElement).checked,
              );
            }
          "
        />
        <label :for="getInputKey(part.input.key)">{{ part.input.label }}</label>
      </div>
      <div v-else-if="part.input" class="input-row">
        <label :for="getInputKey(part.input.key)">{{ part.input.label }}</label>
        <div :class="{ 'error-input': part.input.error }">
          <select
            v-if="
              inputs.get(part.input.key) !== undefined &&
              part.input.type === 'select'
            "
            :id="getInputKey(part.input.key)"
            :aria-invalid="part.input.error ? true : undefined"
            :aria-describedby="
              part.input.error ? errorId(part.input.key) : undefined
            "
            :required="part.input.required"
            :value="getInputValue(props.contentKey, part.input.key)"
            @change="
              (event: Event) => {
                setInputValue(
                  props.contentKey,
                  part.input?.key,
                  (event.target as HTMLSelectElement).value,
                );
              }
            "
          >
            <option
              v-for="option in part.input.options"
              :key="option.value"
              :value="option.value"
            >
              {{ option.label }}
            </option>
          </select>
          <input
            v-else-if="inputs.get(part.input.key) !== undefined"
            :id="getInputKey(part.input.key)"
            :ref="
              (el) => {
                if (part.input?.autofocus) autofocusElement = el;
              }
            "
            :aria-invalid="part.input.error ? true : undefined"
            :aria-describedby="
              part.input.error ? errorId(part.input.key) : undefined
            "
            :required="part.input.required"
            :type="part.input.type"
            :autocomplete="part.input.autocomplete"
            :value="getInputValue(props.contentKey, part.input.key)"
            @input="
              (event: Event) => {
                setInputValue(
                  props.contentKey,
                  part.input?.key,
                  (event.target as HTMLInputElement).value,
                );
              }
            "
          />
          <FadeTransition>
            <div
              v-if="part.input.error"
              :id="errorId(part.input.key)"
              class="error-message"
              role="alert"
            >
              {{ part.input.error }}
            </div>
          </FadeTransition>
        </div>
      </div>
    </div>
  </div>
</template>

<style lang="less" scoped>
@import (reference) "@agdb-studio/design/src/styles/breakpoints.less";

.agdb-content {
  p {
    margin-bottom: 1rem;
  }
}
.table-wrapper {
  overflow-x: auto;
}
.content-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 0.85rem;

  th,
  td {
    border: 1px solid var(--color-border);
    padding: 0.4rem 0.6rem;
    text-align: left;
    vertical-align: top;
  }
  th {
    background-color: var(--color-background-soft);
    white-space: nowrap;
  }
  .cell-break-all {
    word-break: break-all;
    max-width: 400px;
  }
  .row-actions {
    white-space: nowrap;
    .button-small {
      padding: 0.2rem 0.5rem;
      font-size: 0.75rem;
    }
    .session-logout {
      --backgroundColor: var(--red-2);
      --color: var(--white);
      --borderColor: transparent;
    }
  }
}
.input-row {
  display: grid;
  grid-template-columns: minmax(60px, 170px) minmax(150px, 1fr);
  grid-gap: 1rem;
  margin-bottom: 1rem;
  position: relative;

  label {
    justify-self: end;
    align-self: center;
  }

  input,
  select {
    width: 100%;
    padding: 0.2rem;
    border: 1px solid var(--color-border-hover);
    border-radius: 5px;
    transition: outline 0.3s ease;
  }
  .error-input {
    input,
    select {
      outline: 2px solid var(--error-color);
    }
  }
}
// Under the field, in the flow: it never covers what the user is typing.
.error-message {
  font-size: 0.8rem;
  margin-top: 0.3rem;
  color: var(--error-color);
}

.checkbox {
  margin-right: 0.5rem;
}

@media (max-width: @bp-sm-max) {
  .input-row {
    grid-template-columns: 1fr;
  }
}
</style>
