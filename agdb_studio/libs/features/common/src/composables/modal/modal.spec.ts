import { describe, beforeEach, vi, it, expect } from "vitest";
import useModal from "./modal";
import { convertArrayOfStringsToContent } from "../content/utils";
import { useContentInputs } from "../content/inputs";
import { KEY_MODAL } from "./constants";

describe("Modal", () => {
  const { openModal, closeModal } = useModal();
  beforeEach(() => {
    closeModal();
  });
  it("shows a modal", () => {
    openModal({
      header: "Test Header",
      content: convertArrayOfStringsToContent(["Test Body"]),
    });
    expect(useModal().modalIsVisible.value).toBe(true);
  });
  it("hides a modal", () => {
    openModal({
      header: "Test Header",
      content: convertArrayOfStringsToContent(["Test Body"]),
    });
    closeModal();
    expect(useModal().modalIsVisible.value).toBe(false);
  });
  it("shows a modal with custom buttons", () => {
    openModal({
      header: "Test Header",
      content: convertArrayOfStringsToContent(["Test Body"]),
      buttons: [
        {
          className: "button",
          text: "Custom Button",
          action: () => {},
        },
      ],
    });
    expect(useModal().buttons.value).toHaveLength(2);
    expect(useModal().buttons.value[0]?.text).toBe("Custom Button");
  });
  it("calls onConfirm when confirm button is clicked and hides the modal when succesful", () => {
    const onConfirm = vi.fn().mockReturnValue(true);
    openModal({
      header: "Test Header",
      content: convertArrayOfStringsToContent(["Test Body"]),
      onConfirm,
    });
    useModal().buttons.value[1]?.action();
    expect(onConfirm).toHaveBeenCalled();
    expect(useModal().modalIsVisible.value).toBe(false);
  });
  it("calls onConfirm when confirm button is clicked and hides the modal when onConfirm returns a promise that resolves to true", async () => {
    const onConfirm = vi.fn().mockResolvedValue(true);
    openModal({
      header: "Test Header",
      content: convertArrayOfStringsToContent(["Test Body"]),
      onConfirm,
    });
    await useModal().buttons.value[1]?.action();
    expect(onConfirm).toHaveBeenCalled();
    expect(useModal().modalIsVisible.value).toBe(false);
  });
  it("does not hide the modal when onConfirm returns false", () => {
    const onConfirm = vi.fn().mockReturnValue(false);
    openModal({
      header: "Test Header",
      content: convertArrayOfStringsToContent(["Test Body"]),
      onConfirm,
    });
    useModal().buttons.value[1]?.action();
    expect(onConfirm).toHaveBeenCalled();
    expect(useModal().modalIsVisible.value).toBe(true);
  });
  it("does not hide the modal when onConfirm returns a promise that resolves to false", async () => {
    const onConfirm = vi.fn().mockResolvedValue(false);
    openModal({
      header: "Test Header",
      content: convertArrayOfStringsToContent(["Test Body"]),
      onConfirm,
    });
    await useModal().buttons.value[1]?.action();
    expect(onConfirm).toHaveBeenCalled();
    expect(useModal().modalIsVisible.value).toBe(true);
  });
  it("does not hide the modal when onConfirm returns a promise that rejects", async () => {
    const onConfirm = vi.fn().mockRejectedValue(false);
    openModal({
      header: "Test Header",
      content: convertArrayOfStringsToContent(["Test Body"]),
      onConfirm,
    });
    await useModal().buttons.value[1]?.action();
    expect(onConfirm).toHaveBeenCalled();
    expect(useModal().modalIsVisible.value).toBe(true);
  });
  it("exposes confirmLoading", () => {
    expect(useModal().confirmLoading.value).toBe(false);
  });
  it("sets confirmLoading to true while async onConfirm is pending", async () => {
    let resolveConfirm: (value: boolean) => void = () => {};
    const onConfirm = vi.fn().mockImplementation(
      () =>
        new Promise<boolean>((resolve) => {
          resolveConfirm = resolve;
        }),
    );
    openModal({
      header: "Test Header",
      content: convertArrayOfStringsToContent(["Test Body"]),
      onConfirm,
    });
    const confirmPromise = useModal().buttons.value[1]?.action();
    expect(useModal().confirmLoading.value).toBe(true);
    resolveConfirm(true);
    await confirmPromise;
    expect(useModal().confirmLoading.value).toBe(false);
  });
  it("does not call onConfirm and does not hide the modal if check input rules is false", () => {
    const onConfirm = vi.fn().mockReturnValue(true);
    openModal({
      header: "Test Header",
      content: [
        ...convertArrayOfStringsToContent(["Test Body"]),
        {
          input: {
            key: "test",
            label: "Test",
            type: "text",
            required: true,
          },
        },
      ],
      onConfirm,
    });
    useModal().buttons.value[1]?.action();
    expect(onConfirm).not.toHaveBeenCalled();
    expect(useModal().modalIsVisible.value).toBe(true);
  });

  it("sets default if no header or content is provided", () => {
    openModal({});
    expect(useModal().modal.header).toBe("");
    expect(useModal().modal.content).toHaveLength(0);
  });
  it("adds inputs to the store", () => {
    const { getInputValue, setInputValue } = useContentInputs();
    setInputValue(KEY_MODAL, "test", "test");
    expect(getInputValue(KEY_MODAL, "test")).toBe(undefined);
    openModal({
      header: "Test Header",
      content: [
        {
          input: {
            key: "test",
            label: "New name",
            type: "text",
            autofocus: true,
          },
        },
      ],
    });
    setInputValue(KEY_MODAL, "test", "test");
    expect(getInputValue(KEY_MODAL, "test")).toBe("test");
  });

  describe("askConfirm", () => {
    const { askConfirm, handleConfirm, modalIsVisible } = useModal();

    it("resolves true when confirmed", async () => {
      const answer = askConfirm({ header: "Discard?", danger: true });
      expect(modalIsVisible.value).toBe(true);
      await handleConfirm();
      await expect(answer).resolves.toBe(true);
      expect(modalIsVisible.value).toBe(false);
    });

    it("resolves false when cancelled", async () => {
      const answer = askConfirm({ header: "Discard?" });
      closeModal();
      await expect(answer).resolves.toBe(false);
    });

    it("resolves false when another modal replaces it", async () => {
      const answer = askConfirm({ header: "Discard?" });
      const onClose = vi.fn();
      openModal({ header: "Other", onClose });
      await expect(answer).resolves.toBe(false);
      closeModal();
      closeModal();
      expect(onClose).toHaveBeenCalledOnce();
    });
  });
});
