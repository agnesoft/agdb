<script lang="ts" setup>
import useModal from "../../composables/modal/modal";
import { ClCloseMd } from "@kalimahapps/vue-icons";
import SpinnerIcon from "@agdb-studio/design/src/components/icons/SpinnerIcon.vue";
import AgdbContent from "../content/AgdbContent.vue";
import { KEY_MODAL } from "../../composables/modal/constants";
import { nextTick, onBeforeUnmount, ref, useId, watch } from "vue";

const {
  modal,
  buttons,
  closeModal,
  modalIsVisible,
  openedCount,
  confirmLoading,
  handleConfirm,
} = useModal();

const headerId = useId();
const dialogElement = ref<HTMLElement>();
const confirmElement = ref<HTMLElement>();
const cancelElement = ref<HTMLElement>();

/** Where focus was before opening, to return there on close. */
let returnFocus: HTMLElement | undefined;

const setOpen = (open: boolean) => {
  // The page behind does not scroll while the dialog is open.
  document.body.style.overflow = open ? "hidden" : "";
};

const initialFocus = () => {
  if (modal.content.some((part) => part.input?.autofocus)) return;
  // A destructive confirm starts on Cancel, so Enter does not destroy.
  const target = modal.danger
    ? cancelElement.value
    : (confirmElement.value ?? cancelElement.value);
  target?.focus();
};

watch(modalIsVisible, (visible) => {
  setOpen(visible);
  if (!visible) {
    if (returnFocus?.isConnected) returnFocus.focus();
    returnFocus = undefined;
    return;
  }
  const active = document.activeElement;
  returnFocus = active instanceof HTMLElement ? active : undefined;
});
// Also when a dialog replaces a visible one: the focused button may be gone.
watch(openedCount, async () => {
  await nextTick();
  if (modalIsVisible.value) initialFocus();
});

onBeforeUnmount(() => setOpen(false));

const close = () => {
  if (!confirmLoading.value) closeModal();
};

const FOCUSABLE =
  "button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex='-1'])";

/** Keeps Tab inside the dialog and closes it with Escape. */
// The background swallows presses beside the dialog, so focus stays in it
// (Tab and Escape keep working).
const onKeydown = (event: KeyboardEvent) => {
  if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    close();
    return;
  }
  if (event.key !== "Tab" || !dialogElement.value) return;
  const focusable = [
    ...dialogElement.value.querySelectorAll<HTMLElement>(FOCUSABLE),
  ];
  const first = focusable[0];
  const last = focusable[focusable.length - 1];
  const active = document.activeElement;
  if (event.shiftKey && (active === first || active === dialogElement.value)) {
    event.preventDefault();
    last?.focus();
  } else if (!event.shiftKey && active === last) {
    event.preventDefault();
    first?.focus();
  }
};

const buttonRef =
  (type: string | undefined, testId: string | undefined) => (el: unknown) => {
    const button = el instanceof HTMLElement ? el : undefined;
    if (type === "submit") confirmElement.value = button;
    else if (testId === "close") cancelElement.value = button;
  };
</script>

<template>
  <div v-if="modalIsVisible" class="modal-background" @mousedown.self.prevent>
    <section
      ref="dialogElement"
      :class="[
        'modal',
        { 'modal-wide': modal.wide, 'modal-danger': modal.danger },
      ]"
      role="dialog"
      aria-modal="true"
      :aria-labelledby="headerId"
      tabindex="-1"
      @keydown="onKeydown"
    >
      <header class="modal-header">
        <h3 :id="headerId">{{ modal.header }}</h3>
        <button
          class="button button-transparent"
          data-testid="close-modal"
          type="button"
          aria-label="Close dialog"
          :disabled="confirmLoading"
          @click="closeModal"
        >
          <ClCloseMd aria-hidden="true" />
        </button>
      </header>
      <!-- Enter in a field submits: confirm, never a page reload. -->
      <form id="modal-form" @submit.prevent="handleConfirm">
        <AgdbContent
          :content="modal.content"
          :content-key="KEY_MODAL"
          class="modal-body"
        />
      </form>
      <footer class="modal-footer">
        <SpinnerIcon v-if="confirmLoading" role="status" aria-label="Working" />
        <button
          v-for="button in buttons"
          :key="button.text"
          :ref="buttonRef(button.type, button.testId)"
          :class="button.className"
          :type="button.type ?? 'button'"
          :form="button.type === 'submit' ? 'modal-form' : undefined"
          :disabled="confirmLoading && button.type === 'submit'"
          :data-testid="`modal-button-${button.testId ?? button.text.replace(/\s+/g, '-').toLowerCase()}`"
          @click.prevent="button.action"
        >
          {{ button.text }}
        </button>
      </footer>
    </section>
  </div>
</template>

<style lang="less" scoped>
.modal-background {
  position: fixed;
  top: 0;
  left: 0;
  width: 100vw;
  height: 100vh;
  background-color: var(--overlay-color);
  display: flex;
  justify-content: center;
  align-items: center;
  z-index: var(--z-index-modal);
}
.modal {
  background-color: var(--color-background-soft);
  border: 1px solid var(--color-border);
  border-radius: 5px;
  box-shadow: 0 0 10px var(--shadow-color);
  max-width: 90%;
  width: 30rem;
}
.modal-wide {
  width: 60rem;
}
.modal-danger {
  border-top: 3px solid var(--error-color);
}
.modal-header {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 0.6rem 1rem;
  border-bottom: 1px solid var(--color-border);
}
.modal-body {
  padding: 1rem;
  max-height: 60vh;
  overflow-y: auto;
  p {
    margin-bottom: 1rem;
  }
}
.modal-footer {
  display: flex;
  justify-content: flex-end;
  padding: 1rem;
  border-top: 1px solid var(--color-border);
  gap: 1rem;
  align-items: center;
}
</style>
