<script lang="ts" setup>
import { nextTick, ref, type PropType } from "vue";
import { AkCheck, AkChevronRightSmall } from "@kalimahapps/vue-icons";
import SlideUpTransition from "@agdb-studio/design/src/components/transitions/SlideUpTransition.vue";
import type { Action } from "../../composables/content/types";

const props = defineProps({
  actions: { type: Array as PropType<Action<undefined>[]>, required: true },
  /** Accessible name of the menu. */
  label: { type: String, required: false, default: undefined },
});

const emit = defineEmits<{
  /** A submenu asks to close and give focus back to its parent item. */
  (e: "close"): void;
}>();

const menuElement = ref<HTMLElement>();
const openedSubmenu = ref<string>();
const submenuLeft = ref(false);
const openSubmenu = async (key: string, item: EventTarget | null) => {
  if (openedSubmenu.value === key) return;
  openedSubmenu.value = key;
  submenuLeft.value = false;
  await nextTick();
  const submenu =
    item instanceof HTMLElement ? item.querySelector(".sub-menu") : null;
  if (openedSubmenu.value === key && submenu) {
    submenuLeft.value =
      submenu.getBoundingClientRect().right >
      document.documentElement.clientWidth;
  }
};

/** The items of this menu, not of its submenus. */
const ownItems = (): HTMLElement[] => [
  ...(menuElement.value?.querySelectorAll<HTMLElement>(
    ":scope > li > [role^=menuitem]",
  ) ?? []),
];

const focusItem = (index: number) => {
  const items = ownItems();
  items[(index + items.length) % items.length]?.focus();
};

const onItemClick = (action: Action<undefined>, event: MouseEvent) => {
  if (action.actions) {
    // Opening a submenu is not a choice: keep the menu open. Clicks
    // on its items bubble through here and must still close it.
    const own =
      event.target instanceof Element &&
      event.target.closest(".menu-item") === event.currentTarget;
    if (own) event.stopPropagation();
    void openSubmenu(action.key, event.currentTarget);
  }
  action.action?.({ event, params: undefined });
};

const openSubmenuWithKeyboard = async (
  action: Action<undefined>,
  li: HTMLElement,
) => {
  await openSubmenu(action.key, li);
  li.querySelector<HTMLElement>(".sub-menu [role^=menuitem]")?.focus();
};

const closeSubmenu = (index: number) => {
  openedSubmenu.value = undefined;
  focusItem(index);
};

const onKeydown = (
  event: KeyboardEvent,
  action: Action<undefined>,
  index: number,
) => {
  const item = event.currentTarget;
  const li = item instanceof HTMLElement ? item.parentElement : null;
  /* v8 ignore if -- @preserve: the handler sits on an item in its <li> */
  if (!(item instanceof HTMLElement) || !li) return;
  const count = props.actions.length;
  const moves: Record<string, number> = {
    ArrowDown: index + 1,
    ArrowUp: index - 1,
    Home: 0,
    End: count - 1,
  };
  const move = moves[event.key];
  if (move !== undefined) {
    focusItem(move);
  } else if (event.key === "ArrowRight" && action.actions) {
    void openSubmenuWithKeyboard(action, li);
  } else if (event.key === "ArrowLeft") {
    emit("close");
  } else if (event.key === " " || event.key === "Enter") {
    if (action.actions) void openSubmenuWithKeyboard(action, li);
    else item.click();
  } else {
    return;
  }
  event.preventDefault();
  event.stopPropagation();
};
</script>

<template>
  <ul
    ref="menuElement"
    class="agdb-menu"
    role="menu"
    :aria-label="props.label"
    @mouseleave="openedSubmenu = undefined"
  >
    <li
      v-for="(action, index) in props.actions"
      :key="action.key"
      class="menu-item"
      :class="{
        danger: action.danger,
        'danger-start':
          action.danger && index > 0 && !props.actions[index - 1]?.danger,
      }"
      role="none"
      :data-key="action.key"
      :data-testid="`menu-item-${action.key}`"
      @click.prevent="(event: MouseEvent) => onItemClick(action, event)"
      @mouseover="openSubmenu(action.key, $event.currentTarget)"
    >
      <a
        href="#"
        :role="action.checked === undefined ? 'menuitem' : 'menuitemradio'"
        :aria-checked="action.checked"
        tabindex="-1"
        :aria-haspopup="action.actions ? 'menu' : undefined"
        :aria-expanded="
          action.actions ? openedSubmenu === action.key : undefined
        "
        :class="{
          active: openedSubmenu === action.key && action.actions,
        }"
        @keydown="(event: KeyboardEvent) => onKeydown(event, action, index)"
      >
        <AkCheck
          v-if="action.checked !== undefined"
          class="check-icon"
          :class="{ unchecked: !action.checked }"
          aria-hidden="true"
        />
        {{ action.label }}
        <span v-if="action.actions" class="menu-item-button" aria-hidden="true">
          <AkChevronRightSmall />
        </span>
      </a>
      <SlideUpTransition>
        <AgdbMenu
          v-if="openedSubmenu === action.key && action.actions"
          class="sub-menu"
          :class="{ 'sub-menu-left': submenuLeft }"
          :actions="action.actions"
          :label="action.label"
          @close="closeSubmenu(index)"
        />
      </SlideUpTransition>
    </li>
  </ul>
</template>

<style lang="less" scoped>
.menu-item {
  cursor: pointer;
  transition:
    background-color 0.2s,
    color 0.2s;
  position: relative;
  &:hover {
    background-color: var(--color-background-active);
    color: var(--black);
  }
  &:first-child {
    border-top-left-radius: 0.5rem;
    border-top-right-radius: 0.5rem;
  }
  &:last-child {
    border-bottom-left-radius: 0.5rem;
    border-bottom-right-radius: 0.5rem;
  }

  a {
    padding: 0.5rem;
    display: block;
    color: var(--color-text);
    text-decoration: none;
    opacity: none;
    transition: color 0.2s;
    width: 100%;
    height: 100%;
    &:hover,
    &:focus-visible,
    &.active {
      color: var(--black);
      background-color: var(--color-background-active);
      outline: none;
    }
  }
}
.menu-item-button {
  float: right;
}
// Dangerous items come last, set apart by a line.
.menu-item.danger > a {
  color: var(--error-color);
}
.menu-item.danger-start {
  border-top: 1px solid var(--color-border);
}
.check-icon {
  vertical-align: -0.15em;
  margin-right: 0.3rem;
  &.unchecked {
    visibility: hidden;
  }
}
.agdb-menu,
::v-deep(.agdb-menu) {
  color: var(--color-text);
  background-color: var(--color-background-mute);
  min-width: 10rem;
  box-shadow: 0 8px 16px 0 var(--shadow-color);
  z-index: 1;
  border: 1px solid var(--color-border);
  border-radius: 0.5rem;
}
.sub-menu {
  position: absolute;
  left: calc(100% - 2rem);
  top: 0.5rem;
  &.sub-menu-left {
    left: auto;
    right: calc(100% - 2rem);
  }
}
</style>
