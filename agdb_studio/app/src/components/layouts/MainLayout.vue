<script lang="ts" setup>
import { RouterLink, RouterView, useRoute } from "vue-router";
import LogoIcon from "@agdb-studio/design/src/components/icons/LogoIcon.vue";
import AgdbModal from "@agdb-studio/common/src/components/modal/AgdbModal.vue";
import FadeTransition from "@agdb-studio/design/src/components/transitions/FadeTransition.vue";
import NotificationViewer from "@agdb-studio/notification/src/components/NotificationViewer.vue";
import ProfileDropdown from "@agdb-studio/profile/src/components/ProfileDropdown.vue";
import ClusterStatusIndicator from "@agdb-studio/cluster/src/components/ClusterStatusIndicator.vue";
import { computed, ref, watch } from "vue";
import { useAdmin } from "@agdb-studio/profile/src/composables/admin";
import { ClCloseMd, ClMenuAlt01 } from "@kalimahapps/vue-icons";

const { isAdminView } = useAdmin();

/** On narrow screens the navigation opens from a menu button. */
const navOpen = ref(false);
const navToggle = ref<HTMLButtonElement>();
const closeNav = (refocus = false) => {
  if (!navOpen.value) return;
  navOpen.value = false;
  if (refocus) navToggle.value?.focus();
};
const route = useRoute();
watch(
  () => route.fullPath,
  () => closeNav(),
);

const homeLink = computed(() => (isAdminView.value ? "/admin" : "/"));

/** Each link and the pages (route names) it leads to, e.g. a database's query page. */
const links = computed(() => {
  if (isAdminView.value) {
    return [
      { to: "/admin", text: "Status", pages: ["admin"] },
      {
        to: "/admin/db",
        text: "Databases",
        pages: ["admin-db", "admin-query"],
      },
      {
        to: "/admin/dashboards",
        text: "Dashboards",
        pages: ["admin-dashboards", "admin-dashboard"],
      },
      { to: "/admin/users", text: "Users", pages: ["admin-users"] },
    ];
  }
  return [
    { to: "/db", text: "Databases", pages: ["db", "query"] },
    {
      to: "/dashboards",
      text: "Dashboards",
      pages: ["dashboards", "dashboard"],
    },
  ];
});

const isCurrent = (pages: string[]) => pages.includes(String(route.name));
</script>

<template>
  <div class="main-layout">
    <a href="#main-content" class="skip-nav">Skip to content</a>
    <header>
      <RouterLink
        :to="homeLink"
        class="logo-wrapper"
        :aria-label="
          isAdminView ? 'agdb studio admin home' : 'agdb studio home'
        "
      >
        <LogoIcon />
        <span v-if="isAdminView" class="admin-label" aria-hidden="true">
          admin
        </span>
      </RouterLink>

      <button
        ref="navToggle"
        type="button"
        class="button button-transparent nav-toggle"
        aria-controls="main-nav"
        :aria-expanded="navOpen"
        :aria-label="navOpen ? 'Close menu' : 'Open menu'"
        data-testid="nav-toggle"
        @click="navOpen = !navOpen"
      >
        <ClCloseMd v-if="navOpen" aria-hidden="true" />
        <ClMenuAlt01 v-else aria-hidden="true" />
      </button>
      <nav
        id="main-nav"
        aria-label="Main navigation"
        :class="{ open: navOpen }"
        @keydown.esc="closeNav(true)"
      >
        <RouterLink
          v-for="link of links"
          :key="link.to"
          :to="link.to"
          :class="{ current: isCurrent(link.pages) }"
          :aria-current="isCurrent(link.pages) ? 'page' : undefined"
          >{{ link.text }}</RouterLink
        >
      </nav>
      <div class="header-actions">
        <ClusterStatusIndicator />
        <ProfileDropdown />
      </div>
    </header>
    <main id="main-content">
      <RouterView />
    </main>
    <NotificationViewer />
    <FadeTransition>
      <AgdbModal />
    </FadeTransition>
  </div>
</template>

<style lang="less" scoped>
@import (reference) "@agdb-studio/design/src/styles/breakpoints.less";

.skip-nav {
  position: absolute;
  left: -9999px;
  top: auto;
  width: 1px;
  height: 1px;
  overflow: hidden;
  &:focus {
    position: static;
    width: auto;
    height: auto;
    padding: 0.5rem 1rem;
    background: var(--color-background);
    color: var(--color-text);
    z-index: var(--z-index-modal);
  }
}

.main-layout {
  min-height: 100dvh;
  display: grid;
  grid-template-columns: 1fr;
  grid-template-rows: max-content 1fr;
  grid-template-areas:
    "header"
    "main";
  overflow: hidden;
}

header {
  grid-area: header;
  line-height: 1.5;
  position: relative;
  display: flex;
  align-items: center;
  gap: 1rem;
  padding: 0.25rem 1rem;
  --logo-icon-size: 48px;
}

main {
  grid-area: main;
  flex-grow: 1;
  padding: 1rem;
  max-width: 100vw;
  min-width: 0;
}

.logo-wrapper {
  position: relative;
  // Flex: no gap under the inline logo for the text baseline.
  display: flex;
  flex-shrink: 0;
}

.admin-label {
  font-size: 0.7rem;
  // Not the theme's error colour: white text needs the dark red in both.
  background-color: var(--red);
  color: var(--white);
  padding: 0 0.4rem;
  border-radius: 5px;
  position: absolute;
  bottom: -0.2rem;
  right: -0.6rem;
}

nav a:not(.current) {
  color: var(--color-text);
}

/* The current page (or one under it) is marked by more than its colour. */
nav a.current {
  font-weight: 600;
  text-decoration: underline;
  text-decoration-thickness: 2px;
  text-underline-offset: 0.3em;
}

.header-actions {
  display: flex;
  align-items: center;
  gap: 1rem;
  margin-left: auto;
  min-width: 0;
}

/* Phones and small tablets: the navigation opens below the header. */
@media (max-width: @bp-md-max) {
  .nav-toggle {
    display: inline-flex;
    align-items: center;
    font-size: 1.4rem;
    padding: 0.3rem;
  }
  nav {
    display: none;
    position: absolute;
    top: 100%;
    left: 0;
    right: 0;
    z-index: var(--z-index-dropdown);
    flex-direction: column;
    padding: 0.5rem 0;
    background-color: var(--color-background);
    border-bottom: 1px solid var(--color-border);
    box-shadow: 0 8px 16px var(--shadow-color);
    &.open {
      display: flex;
    }
    a {
      padding: 0.75rem 1.5rem;
    }
  }
  .header-actions {
    gap: 0.5rem;
  }
}

@media (min-width: @bp-md) {
  header {
    --logo-icon-size: 64px;
    gap: 2rem;
  }
  .nav-toggle {
    display: none;
  }
  nav {
    display: flex;
    a {
      display: inline-block;
      padding: 0 1rem;
      border-left: 1px solid var(--color-border);
      &:first-of-type {
        border: 0;
        padding-left: 0;
      }
    }
  }
}
</style>
