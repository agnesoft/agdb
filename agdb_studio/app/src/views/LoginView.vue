<script lang="ts" setup>
import LogoIcon from "@agdb-studio/design/src/components/icons/LogoIcon.vue";
import LoginForm from "@agdb-studio/profile/src/components/LoginForm.vue";
import NotificationViewer from "@agdb-studio/notification/src/components/NotificationViewer.vue";
</script>

<template>
  <main class="login-view">
    <div class="wrapper">
      <h1><LogoIcon />Log in</h1>
      <LoginForm />
    </div>
    <!-- Connection errors happen before logging in too. -->
    <NotificationViewer />
  </main>
</template>

<style lang="less" scoped>
.login-view {
  min-height: 100vh;
  min-height: 100dvh;
  box-sizing: border-box;
  padding: 1rem;
  display: flex;
  flex-direction: column;
  justify-content: center;
  align-items: center;
  --logo-icon-size: 60px;

  .wrapper {
    width: min(300px, 100%);
  }

  h1 {
    margin-bottom: 0.6rem;
    padding-bottom: 0.3rem;
    border-bottom: 1px solid var(--color-text);
    display: flex;
    justify-content: flex-start;
    align-items: flex-end;
    gap: 1rem;
  }
}
</style>
