<script lang="ts" setup>
import { nextTick, onMounted, onUnmounted, ref } from "vue";
import AgdbMenu from "@agdb-studio/common/src/components/menu/AgdbMenu.vue";
import type { Action } from "@agdb-studio/common/src/composables/content/types";
import type { PaletteSlot } from "../../utils/graphColorRules";
import ColorSwatchPicker from "./ColorSwatchPicker.vue";

const props = withDefaults(
  defineProps<{
    x: number;
    y: number;
    title?: string;
    actions: Action<undefined>[];
    /** When given, a row of swatches sets the element's own colour. */
    palette?: readonly string[];
    color?: PaletteSlot;
  }>(),
  { title: "", palette: undefined, color: undefined },
);

const emit = defineEmits<{
  close: [];
  color: [slot: PaletteSlot | undefined];
}>();

const pickColor = (slot: PaletteSlot | undefined) => {
  emit("color", slot);
  emit("close");
};

const menuRef = ref<HTMLElement>();

/** Size assumed until the menu is measured. */
const MENU_WIDTH = 200;
const MENU_HEIGHT = 240;

/** Keeps the menu inside the viewport, using its measured size once shown. */
const place = (width: number, height: number) => ({
  left: `${Math.max(0, Math.min(props.x, window.innerWidth - width))}px`,
  top: `${Math.max(0, Math.min(props.y, window.innerHeight - height))}px`,
});
const position = ref(place(MENU_WIDTH, MENU_HEIGHT));

/** Where focus was, to return there when the menu closes. */
let returnFocus: Element | null = null;

const onPointerDown = (event: Event) => {
  const inside =
    event.target instanceof Node && menuRef.value?.contains(event.target);
  if (!inside) {
    emit("close");
  }
};

const onKeydown = (event: KeyboardEvent) => {
  if (event.key === "Escape") {
    emit("close");
  }
};

onMounted(async () => {
  document.addEventListener("pointerdown", onPointerDown, true);
  document.addEventListener("keydown", onKeydown);
  returnFocus = document.activeElement;
  await nextTick();
  const rect = menuRef.value?.getBoundingClientRect();
  if (rect?.width && rect.height) {
    position.value = place(rect.width, rect.height);
  }
  // Keyboard users land on the first choice.
  menuRef.value?.querySelector<HTMLElement>("[role^=menuitem]")?.focus();
});

onUnmounted(() => {
  document.removeEventListener("pointerdown", onPointerDown, true);
  document.removeEventListener("keydown", onKeydown);
  if (returnFocus instanceof HTMLElement && returnFocus.isConnected) {
    returnFocus.focus();
  }
});
</script>

<template>
  <Teleport to="body">
    <div
      ref="menuRef"
      class="graph-context-menu"
      :style="position"
      data-testid="graph-context-menu"
      @contextmenu.prevent
    >
      <div v-if="props.title" class="menu-title">{{ props.title }}</div>
      <AgdbMenu :actions="props.actions" :label="props.title || 'Actions'" />
      <div
        v-if="props.palette?.length"
        class="menu-colors"
        data-testid="menu-colors"
      >
        <span class="menu-colors-label">Colour</span>
        <ColorSwatchPicker
          inline
          :palette="props.palette"
          :model-value="props.color"
          label="Colour of this element"
          @update:model-value="pickColor"
        />
      </div>
    </div>
  </Teleport>
</template>

<style lang="less" scoped>
.graph-context-menu {
  position: fixed;
  z-index: var(--z-index-context-menu);
}
.menu-colors {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  margin-top: 0.25rem;
  padding: 0.35rem 0.5rem;
  font-size: 0.8rem;
  border-radius: 0.3rem;
  background-color: var(--color-background-mute);
  border: 1px solid var(--color-border);
}
.menu-colors-label {
  color: var(--color-text-muted);
}
.menu-title {
  font-size: 0.8rem;
  color: var(--color-text-muted);
  padding: 0 0.5rem 0.25rem;
}
</style>
