import { computed, reactive, ref } from "vue";
import type { Button, Modal } from "./types";
import { useContentInputs } from "../content/inputs";
import { KEY_MODAL } from "./constants";
import type { Content } from "../content/types";

const { addInput, clearInputs, checkInputsRules } = useContentInputs();
const modal: Modal = reactive<Modal>({
  header: "",
  content: [],
});

const modalIsVisible = ref(false);
/** Counts the modals opened, also those opened over a visible one. */
const openedCount = ref(0);

const onConfirm = ref<() => Promise<void | boolean> | boolean>();

const confirmText = ref<string>();

/** Told once when the open modal closes, confirmed or not. */
let onClosed: (() => void) | undefined;

const closeModal = (): void => {
  const closed = onClosed;
  onClosed = undefined;
  modal.header = "";
  modal.content = [];
  modal.wide = undefined;
  modal.danger = undefined;
  modalIsVisible.value = false;
  confirmLoading.value = false;
  clearInputs(KEY_MODAL);
  closed?.();
};

const customButtons = ref<Button[]>([]);

const confirmLoading = ref(false);

const handleConfirm = async (): Promise<void> => {
  if (
    confirmLoading.value ||
    !checkInputsRules(KEY_MODAL) ||
    !onConfirm.value
  ) {
    return;
  }
  confirmLoading.value = true;
  const result = onConfirm.value();
  if (result instanceof Promise) {
    result.then(
      (res: void | boolean) => {
        confirmLoading.value = false;
        if (res !== false) closeModal();
      },
      () => {
        confirmLoading.value = false;
      },
    );
    return;
  } else if (result) {
    confirmLoading.value = false;
    closeModal();
  } else {
    confirmLoading.value = false;
  }
};

const buttons = computed<Button[]>(() => {
  // With something to confirm, closing is cancelling it.
  const defaultButtons: Button[] = [
    {
      className: "button",
      text: onConfirm.value ? "Cancel" : "Close",
      action: closeModal,
      testId: "close",
    },
  ];
  if (onConfirm.value) {
    defaultButtons.push({
      className: modal.danger
        ? "button button-danger"
        : "button button-success",
      text: confirmText.value ?? "Confirm",
      action: handleConfirm,
      type: "submit",
      testId: "confirm",
    });
  }
  return [...customButtons.value, ...defaultButtons];
});

type ShowModalProps = {
  header?: string;
  content?: Content[];
  wide?: boolean;
  /** Confirming destroys or changes data, e.g. deleting a database. */
  danger?: boolean;
  /** Names the action on the confirm button, e.g. "Delete database". */
  confirmText?: string;
  onConfirm?: () => Promise<void | boolean> | boolean;
  buttons?: Button[];
  /** Called once when this modal closes, whether confirmed or not. */
  onClose?: () => void;
};

const openModal = ({
  header,
  content,
  wide,
  danger,
  confirmText: confirmLabel,
  onConfirm: onConfirmFn,
  buttons: extraButtons,
  onClose,
}: ShowModalProps): void => {
  // A modal opened over another one closes that one.
  const replaced = onClosed;
  onClosed = onClose;
  replaced?.();
  modal.header = header ?? "";
  modal.content = content ?? [];
  modal.wide = wide;
  modal.danger = danger;
  confirmText.value = confirmLabel;
  clearInputs(KEY_MODAL);
  content?.forEach((c) => {
    if (c.input) {
      addInput(KEY_MODAL, c.input);
    }
  });

  onConfirm.value = onConfirmFn;
  modalIsVisible.value = true;
  customButtons.value = extraButtons || [];
  openedCount.value++;
};

/**
 * Asks the user to confirm something in the app's modal: resolves `true`
 * when confirmed and `false` when it is closed in any other way.
 */
const askConfirm = (
  props: Omit<ShowModalProps, "onConfirm" | "onClose">,
): Promise<boolean> =>
  new Promise((resolve) => {
    let confirmed = false;
    openModal({
      ...props,
      onConfirm: () => (confirmed = true),
      onClose: () => resolve(confirmed),
    });
  });

export default function useModal() {
  return {
    modal,
    buttons,
    modalIsVisible,
    openedCount,
    confirmLoading,
    closeModal,
    openModal,
    askConfirm,
    onConfirm,
    handleConfirm,
  };
}
