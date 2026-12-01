import { describe, beforeEach, it, expect, vi } from "vitest";
import useModal from "../../composables/modal/modal";
import AgdbModal from "./AgdbModal.vue";
import { mount, flushPromises } from "@vue/test-utils";
import { convertArrayOfStringsToContent } from "../../composables/content/utils";

describe("AgdbModal", () => {
  const { openModal, closeModal } = useModal();
  beforeEach(() => {
    closeModal();
  });

  it("shows a modal when called", async () => {
    const wrapper = mount(AgdbModal, {
      attachTo: document.body,
    });
    expect(wrapper.isVisible()).toBe(false);
    openModal({
      header: "Test Header",
      content: convertArrayOfStringsToContent(["Test Body"]),
    });
    await wrapper.vm.$nextTick();
    expect(wrapper.isVisible()).toBe(true);
  });
  it("hides a modal when clicked on close button", async () => {
    const wrapper = mount(AgdbModal, {
      attachTo: document.body,
    });
    openModal({
      header: "Test Header",
      content: convertArrayOfStringsToContent(["Test Body"]),
    });
    await wrapper.vm.$nextTick();
    await wrapper.find(".modal-footer .button").trigger("click");
    await wrapper.vm.$nextTick();
    expect(wrapper.isVisible()).toBe(false);
  });
  it("hides a modal when clicked on close button in headers", async () => {
    const wrapper = mount(AgdbModal, {
      attachTo: document.body,
    });
    openModal({
      header: "Test Header",
      content: convertArrayOfStringsToContent(["Test Body"]),
    });
    await wrapper.vm.$nextTick();
    await wrapper
      .find(".modal-header .button[data-testid=close-modal]")
      .trigger("click");
    await wrapper.vm.$nextTick();
    expect(wrapper.isVisible()).toBe(false);
  });
  it("shows a modal with custom buttons", async () => {
    const wrapper = mount(AgdbModal, {
      attachTo: document.body,
    });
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
    await wrapper.vm.$nextTick();
    expect(wrapper.findAll(".modal-footer .button")).toHaveLength(2);
    expect(wrapper.find(".modal-footer .button").text()).toBe("Custom Button");
  });
  it("sets focus on the submit button", async () => {
    const wrapper = mount(AgdbModal, {
      attachTo: document.body,
    });
    openModal({
      header: "Test Header",
      content: convertArrayOfStringsToContent(["Test Body"]),
      onConfirm: () => true,
    });
    await wrapper.vm.$nextTick();
    await wrapper.vm.$nextTick();
    expect(wrapper.find(".button[type=submit]").element.matches(":focus")).toBe(
      true,
    );
  });
  it("disables buttons and shows spinner while confirm is loading", async () => {
    let resolveConfirm: (value: boolean) => void = () => {};
    const wrapper = mount(AgdbModal, {
      attachTo: document.body,
    });
    openModal({
      header: "Test Header",
      content: convertArrayOfStringsToContent(["Test Body"]),
      onConfirm: () =>
        new Promise<boolean>((resolve) => {
          resolveConfirm = resolve;
        }),
    });
    await wrapper.vm.$nextTick();

    const confirmButton = wrapper.find(".modal-footer .button[type=submit]");
    await confirmButton.trigger("click");
    await wrapper.vm.$nextTick();

    const submitButtons = wrapper.findAll(".modal-footer .button[type=submit]");
    for (const btn of submitButtons) {
      expect(btn.attributes("disabled")).toBeDefined();
    }
    expect(
      wrapper
        .find(".modal-header .button[data-testid=close-modal]")
        .attributes("disabled"),
    ).toBeDefined();
    expect(wrapper.find(".spinner-icon").exists()).toBe(true);

    resolveConfirm(false);
    await flushPromises();

    for (const btn of wrapper.findAll(".modal-footer .button")) {
      expect(btn.attributes("disabled")).toBeUndefined();
    }
    expect(wrapper.find(".spinner-icon").exists()).toBe(false);
  });
  it("won't set focus on the submit button if content has input with autofocus", async () => {
    const wrapper = mount(AgdbModal, {
      attachTo: document.body,
    });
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
      onConfirm: () => true,
    });
    await wrapper.vm.$nextTick();
    await wrapper.vm.$nextTick();
    expect(wrapper.find(".button[type=submit]").element.matches(":focus")).toBe(
      false,
    );
  });
  it("confirms when the form is submitted, without reloading the page", async () => {
    const wrapper = mount(AgdbModal, { attachTo: document.body });
    const onConfirm = vi.fn(() => true);
    openModal({
      header: "Test Header",
      content: [
        {
          table: {
            headers: ["Name"],
            rows: [["a"]],
            rowActions: [{ label: "Act", onClick: vi.fn() }],
          },
        },
      ],
      onConfirm,
    });
    await wrapper.vm.$nextTick();

    // Row buttons inside the form must not be submit buttons.
    expect(wrapper.find(".row-actions button").attributes("type")).toBe(
      "button",
    );
    const submit = new Event("submit", { cancelable: true });
    wrapper.find("form").element.dispatchEvent(submit);
    await flushPromises();
    expect(submit.defaultPrevented).toBe(true);
    expect(onConfirm).toHaveBeenCalledOnce();
    wrapper.unmount();
  });

  describe("dialog behaviour", () => {
    const open = async (props: Parameters<typeof openModal>[0] = {}) => {
      const wrapper = mount(AgdbModal, { attachTo: document.body });
      openModal({
        header: "Delete thing",
        content: convertArrayOfStringsToContent(["Sure?"]),
        onConfirm: () => true,
        ...props,
      });
      await flushPromises();
      return wrapper;
    };
    const byTestId = (wrapper: ReturnType<typeof mount>, id: string) =>
      wrapper.find(`[data-testid=${id}]`);

    it("is a labelled modal dialog with a named close button", async () => {
      const wrapper = await open();
      const dialog = wrapper.find("[role=dialog]");
      expect(dialog.attributes("aria-modal")).toBe("true");
      const header = wrapper.find(
        `#${CSS.escape(dialog.attributes("aria-labelledby")!)}`,
      );
      expect(header.text()).toBe("Delete thing");
      expect(byTestId(wrapper, "close-modal").attributes("aria-label")).toBe(
        "Close dialog",
      );
      wrapper.unmount();
    });

    it("keeps focus in the dialog when the page beside it is clicked", async () => {
      const wrapper = await open();
      const background = wrapper.find(".modal-background");
      const press = new MouseEvent("mousedown", {
        bubbles: true,
        cancelable: true,
      });
      background.element.dispatchEvent(press);
      expect(press.defaultPrevented).toBe(true);
      // Inside the dialog, a press works as usual.
      const inside = new MouseEvent("mousedown", {
        bubbles: true,
        cancelable: true,
      });
      wrapper.find("[role=dialog]").element.dispatchEvent(inside);
      expect(inside.defaultPrevented).toBe(false);
      wrapper.unmount();
    });

    it("calls the close button Cancel when there is something to confirm", async () => {
      const wrapper = await open();
      expect(byTestId(wrapper, "modal-button-close").text()).toBe("Cancel");
      closeModal();
      openModal({ header: "Info" });
      await flushPromises();
      expect(byTestId(wrapper, "modal-button-close").text()).toBe("Close");
      wrapper.unmount();
    });

    it("starts a destructive confirm on Cancel, with a red named button", async () => {
      const wrapper = await open({ danger: true, confirmText: "Delete thing" });
      const confirm = byTestId(wrapper, "modal-button-confirm");
      expect(confirm.text()).toBe("Delete thing");
      expect(confirm.classes()).toContain("button-danger");
      expect(wrapper.find(".modal").classes()).toContain("modal-danger");
      expect(document.activeElement).toBe(
        byTestId(wrapper, "modal-button-close").element,
      );
      wrapper.unmount();
    });

    it("moves focus into a dialog that replaces a visible one", async () => {
      const wrapper = await open();
      expect(document.activeElement).toBe(
        byTestId(wrapper, "modal-button-confirm").element,
      );
      openModal({
        header: "Really?",
        content: convertArrayOfStringsToContent(["Sure?"]),
        danger: true,
        onConfirm: () => true,
      });
      await flushPromises();
      expect(document.activeElement).toBe(
        byTestId(wrapper, "modal-button-close").element,
      );
      wrapper.unmount();
    });

    it("focuses Close when there is nothing to confirm", async () => {
      const wrapper = await open({ onConfirm: undefined });
      expect(document.activeElement).toBe(
        byTestId(wrapper, "modal-button-close").element,
      );
      wrapper.unmount();
    });

    it("closes with Escape, but not while confirming", async () => {
      const wrapper = await open();
      const { confirmLoading, modalIsVisible } = useModal();
      confirmLoading.value = true;
      await wrapper.find("[role=dialog]").trigger("keydown", { key: "Escape" });
      expect(modalIsVisible.value).toBe(true);
      confirmLoading.value = false;
      await wrapper.find("[role=dialog]").trigger("keydown", { key: "Escape" });
      expect(modalIsVisible.value).toBe(false);
      wrapper.unmount();
    });

    it("keeps Tab inside the dialog", async () => {
      const wrapper = await open();
      const closeX = byTestId(wrapper, "close-modal").element as HTMLElement;
      const confirm = byTestId(wrapper, "modal-button-confirm")
        .element as HTMLElement;
      const dialog = wrapper.find("[role=dialog]");

      confirm.focus();
      await dialog.trigger("keydown", { key: "Tab" });
      expect(document.activeElement).toBe(closeX);

      await dialog.trigger("keydown", { key: "Tab", shiftKey: true });
      expect(document.activeElement).toBe(confirm);

      // From the dialog itself, Shift+Tab goes to the last button too.
      (dialog.element as HTMLElement).focus();
      await dialog.trigger("keydown", { key: "Tab", shiftKey: true });
      expect(document.activeElement).toBe(confirm);

      // In the middle, Tab moves on as usual.
      (byTestId(wrapper, "modal-button-close").element as HTMLElement).focus();
      await dialog.trigger("keydown", { key: "Tab" });
      await dialog.trigger("keydown", { key: "Enter" });
      expect(document.activeElement).toBe(
        byTestId(wrapper, "modal-button-close").element,
      );
      wrapper.unmount();
    });

    it("locks page scroll and returns focus to the trigger on close", async () => {
      const trigger = document.createElement("button");
      document.body.appendChild(trigger);
      trigger.focus();
      const wrapper = await open();
      expect(document.body.style.overflow).toBe("hidden");

      closeModal();
      await flushPromises();
      expect(document.body.style.overflow).toBe("");
      expect(document.activeElement).toBe(trigger);

      // A trigger removed meanwhile is skipped.
      openModal({ header: "Again" });
      await flushPromises();
      trigger.remove();
      closeModal();
      await flushPromises();
      expect(document.activeElement).not.toBe(trigger);

      openModal({ header: "Unmounted" });
      await flushPromises();
      wrapper.unmount();
      expect(document.body.style.overflow).toBe("");
      closeModal();
    });
  });
});
