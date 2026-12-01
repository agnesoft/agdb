// Self-hosted, so the page does not wait on (or need) Google Fonts.
import "@fontsource/red-hat-display/400.css";
import "@fontsource/red-hat-display/600.css";
import "@fontsource/red-hat-display/700.css";
import "./assets/main.css";

import { createApp } from "vue";

import App from "./App.vue";
import { setOnUnauthorized } from "@agdb-studio/api/src/api";
import { createRouter, setOnAdminDenied } from "@agdb-studio/router/src/router";
import { createWebHistory } from "vue-router";
import { createRoutes } from "./router/routes";
import { setupPageTitle } from "./router/pageTitle";
import { setupApiNotifications } from "./composables/apiNotifications";
import { onSessionEnd } from "./composables/sessionEnd";
import { notifyAdminDenied } from "./composables/adminDenied";
import { setupPrintTheme } from "@agdb-studio/common/src/composables/print/print";
import { useTheme } from "@agdb-studio/profile/src/composables/theme";

const router = createRouter({
  history: createWebHistory(import.meta.env.BASE_URL),
  routes: createRoutes(),
});

const app = createApp(App);

setOnUnauthorized(onSessionEnd);
setOnAdminDenied(notifyAdminDenied);

setupApiNotifications();
setupPrintTheme();
useTheme().initTheme();

setupPageTitle(router);

router.onError((error) => {
  console.error("Navigation error:", error);
});

app.use(router);

app.mount("#app");
