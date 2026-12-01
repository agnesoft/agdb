<script lang="ts" setup>
import { onMounted, ref } from "vue";
import { AgdbApiError } from "@agnesoft/agdb_api";
import { ClHide, ClShow } from "@kalimahapps/vue-icons";
import { useAuth } from "@agdb-studio/auth/src/auth";
import { getRouter } from "@agdb-studio/router/src/router";
import {
  takeRedirect,
  takeSessionExpired,
} from "@agdb-studio/router/src/loginRedirect";
import { SESSION_LOGIN_SERVER_URL } from "@agdb-studio/api/src/constants";
import SpinnerIcon from "@agdb-studio/design/src/components/icons/SpinnerIcon.vue";
import { createLogger } from "@agdb-studio/utils/src/logger/logger";

const { login } = useAuth();
const router = getRouter();

const routeServer = router.currentRoute.value.query.server;
const sessionServer = sessionStorage.getItem(SESSION_LOGIN_SERVER_URL);
const defaultServer =
  typeof routeServer === "string" && routeServer.length > 0
    ? routeServer
    : sessionServer && sessionServer.length > 0
      ? sessionServer
      : import.meta.env.VITE_API_URL || "";

const username = ref("");
const password = ref("");
const server = ref(defaultServer);
const cluster = ref(false);
const showPassword = ref(false);
const usernameInput = ref<HTMLInputElement>();

const loading = ref(false);
const error = ref("");
// Shown once: the user was logged out by the server, not by choice.
const sessionExpired = ref(takeSessionExpired());

const clearError = () => {
  error.value = "";
};

const logger = createLogger("LoginForm");

const focusUsernameInput = () => {
  usernameInput.value?.focus();
};

onMounted(() => {
  focusUsernameInput();
});

const unreachable = () =>
  `Can't reach the server${server.value ? ` at ${server.value}` : ""}. Check the address and that the server is running.`;

const describeError = (e: unknown): string => {
  if (e instanceof AgdbApiError) {
    if (e.status === 401) return "Invalid username or password.";
    return `The server could not log you in (${e.status})${e.description ? `: ${e.description}` : "."}`;
  }
  // Fetch rejects with a TypeError when there is no response at all.
  return unreachable();
};

const onLogin = async () => {
  if (loading.value) return;
  loading.value = true;
  clearError();
  sessionExpired.value = false;
  login({
    username: username.value,
    password: password.value,
    server: server.value,
    cluster: cluster.value,
  })
    .then(async (token) => {
      if (!token) {
        // No client: the server could not be connected to.
        loading.value = false;
        error.value = unreachable();
        return;
      }
      logger.info("Login successful for user:", username.value);
      sessionStorage.removeItem(SESSION_LOGIN_SERVER_URL);
      await router.push(takeRedirect(username.value) ?? { name: "home" });
      loading.value = false;
    })
    .catch((e) => {
      logger.error("Login failed:", e);
      loading.value = false;
      error.value = describeError(e);
      password.value = ""; // Clear password field on error
    });
};
</script>

<template>
  <div class="base-form login-form" data-testid="login_form">
    <p
      v-if="sessionExpired"
      class="callout callout-warning notice"
      role="status"
      data-testid="sessionExpired"
    >
      <strong>Session ended.</strong> Log in again to continue where you left
      off.
    </p>
    <form :aria-busy="loading ? 'true' : undefined" @submit.prevent="onLogin">
      <div>
        <div>
          <label for="login-server">Server URL:</label>
          <!-- Text, not url: addresses without a scheme (localhost:3000) work too. -->
          <input
            id="login-server"
            v-model="server"
            type="text"
            inputmode="url"
            required
            spellcheck="false"
            autocapitalize="off"
            data-testid="inputServer"
            autocomplete="url"
            :aria-describedby="error ? 'login-error' : undefined"
          />
        </div>
        <label for="login-username">Username:</label>
        <input
          id="login-username"
          ref="usernameInput"
          v-model="username"
          type="text"
          required
          spellcheck="false"
          autocapitalize="off"
          data-testid="inputUsername"
          autocomplete="username"
          :aria-invalid="error ? 'true' : undefined"
          :aria-describedby="error ? 'login-error' : undefined"
          autofocus
        />
      </div>
      <div>
        <label for="login-password">Password:</label>
        <div class="password-field">
          <input
            id="login-password"
            v-model="password"
            :type="showPassword ? 'text' : 'password'"
            required
            data-testid="inputPassword"
            autocomplete="current-password"
            :aria-invalid="error ? 'true' : undefined"
            :aria-describedby="error ? 'login-error' : undefined"
          />
          <button
            type="button"
            class="toggle-password"
            data-testid="togglePassword"
            :aria-pressed="showPassword"
            :aria-label="showPassword ? 'Hide password' : 'Show password'"
            :title="showPassword ? 'Hide password' : 'Show password'"
            @click="showPassword = !showPassword"
          >
            <ClHide v-if="showPassword" aria-hidden="true" />
            <ClShow v-else aria-hidden="true" />
          </button>
        </div>
      </div>
      <div class="cluster-login">
        <input id="cluster-login" v-model="cluster" type="checkbox" />
        <label for="cluster-login">Log in on all nodes in the cluster</label>
      </div>
      <button
        type="submit"
        class="button button-success button-lg"
        data-testid="buttonLogin"
        :disabled="loading"
      >
        <SpinnerIcon v-if="loading" />
        {{ loading ? "Logging in…" : "Log in" }}
      </button>
      <div
        v-if="error"
        id="login-error"
        class="callout callout-error error-message"
        role="alert"
        data-testid="errorMessage"
      >
        {{ error }}
      </div>
    </form>
  </div>
</template>

<style lang="less" scoped>
.login-form {
  width: min(300px, 100%);
  [type="submit"] {
    width: 100%;
    font-size: 1.2rem;
    margin-top: 0.6rem;
  }
  input {
    border-radius: 0.2rem;
  }
  .button {
    position: relative;
    .spinner-icon {
      position: absolute;
      left: 0.6em;
    }
  }
}

.cluster-login {
  display: flex;
  align-items: center;
  margin-top: 0.5rem;
  label {
    margin: 0;
    margin-left: 0.5rem;
  }
}
.error-message {
  margin-top: 0.75rem;
}
.notice {
  margin-bottom: 0.75rem;
}
.password-field {
  position: relative;
  // The form's space below the field, kept off the input itself: the
  // wrapper is then as tall as the input and the eye centres on it.
  margin-bottom: 10px;
  input {
    margin-bottom: 0;
    width: 100%;
    padding-right: 2.25rem;
    box-sizing: border-box;
  }
  .toggle-password {
    position: absolute;
    top: 50%;
    right: 0.25rem;
    transform: translateY(-50%);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 2rem;
    height: 2rem;
    padding: 0;
    border: none;
    background: none;
    color: var(--color-text);
    font-size: 1.35rem;
    cursor: pointer;
    // The ring stays inside the field.
    &:focus-visible {
      outline-offset: -2px;
    }
  }
}
</style>
