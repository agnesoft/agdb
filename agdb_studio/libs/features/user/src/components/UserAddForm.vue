<script lang="ts" setup>
import { ref } from "vue";
import { useUserStore } from "../composables/userStore";

const username = ref("");
const password = ref("");

const loading = ref(false);

const { addUser, fetchUsers } = useUserStore();

const add = async () => {
  if (!username.value || !password.value) return;
  loading.value = true;
  try {
    await addUser({
      username: username.value,
      password: password.value,
    });
    username.value = "";
    password.value = "";
    await fetchUsers();
  } catch {
    // API error interceptor handles notification
  } finally {
    loading.value = false;
  }
};
</script>

<template>
  <div class="user-add-form">
    <h2>Add User</h2>
    <form id="user-add-form" :aria-busy="loading" @submit.prevent="add">
      <div class="form-group">
        <label for="user-add-username">Username</label>
        <input
          id="user-add-username"
          v-model="username"
          type="text"
          required
          minlength="3"
          autocomplete="off"
          aria-describedby="user-add-username-hint"
          data-testid="username-input"
        />
        <small id="user-add-username-hint" class="hint">
          At least 3 characters.
        </small>
      </div>
      <div class="form-group">
        <label for="user-add-password">Password</label>
        <!-- A new user's password: the browser must not fill in the admin's. -->
        <input
          id="user-add-password"
          v-model="password"
          type="password"
          required
          minlength="8"
          autocomplete="new-password"
          aria-describedby="user-add-password-hint"
          data-testid="password-input"
        />
        <small id="user-add-password-hint" class="hint">
          At least 8 characters.
        </small>
      </div>
      <button
        type="submit"
        class="button"
        :disabled="loading"
        data-testid="add-user-button"
      >
        Add User
      </button>
    </form>
  </div>
</template>

<style lang="less" scoped>
.user-add-form {
  margin: 1rem auto;
  padding: 1rem;
  border: 1px solid var(--color-border);
  border-radius: 0.5rem;
}
.form-group {
  margin: 0.5rem 0;
  display: flex;
  flex-direction: column;
  align-items: flex-start;
}
.hint {
  color: var(--color-text-muted);
}
</style>
