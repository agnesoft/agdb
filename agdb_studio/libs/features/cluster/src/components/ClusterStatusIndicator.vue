<script lang="ts" setup>
import { computed, ref, useId } from "vue";
import { useClusterStatus } from "../composables/clusterStatus";
import {
  PhFillArrowClockwise,
  PhFillCrownSimple,
  PhFillQuestion,
  PhFillWifiHigh,
  PhFillWifiSlash,
  FaUserXmark,
  FaUserCheck,
} from "@kalimahapps/vue-icons";
import FadeTransition from "@agdb-studio/design/src/components/transitions/FadeTransition.vue";
import type { ClusterStatus } from "@agnesoft/agdb_api";

const {
  servers,
  overallStatus,
  isLoading,
  fetchStatus,
  switchingServerAddress,
  activeServer,
  activeNodeLabel,
  isServerActive,
  isUserLoggedInOnServer,
  switchToServer,
} = useClusterStatus();

const detailsId = useId();
const toggleElement = ref<HTMLButtonElement>();
const showDetails = ref(false);
// Opened by a click or key: stays open when the pointer leaves.
const pinned = ref(false);

const handleClick = async () => {
  // Already open from hovering: the click keeps it open.
  if (showDetails.value && !pinned.value) {
    pinned.value = true;
    return;
  }
  showDetails.value = !showDetails.value;
  pinned.value = showDetails.value;
  if (showDetails.value) {
    await fetchStatus();
  }
};

const handleMouseEnter = () => {
  if (showDetails.value) return;
  showDetails.value = true;
  fetchStatus();
};

const handleMouseLeave = () => {
  if (!pinned.value) showDetails.value = false;
};

const closeDetails = () => {
  if (!showDetails.value) return;
  showDetails.value = false;
  pinned.value = false;
  toggleElement.value?.focus();
};

const handleServerClick = async (server: ClusterStatus) => {
  await switchToServer(server);
};

const serverStatusText = (server: ClusterStatus): string => {
  if (switchingServerAddress.value === server.address) {
    return "Connecting...";
  }
  if (!server.status) {
    return "Offline";
  }
  if (isServerActive(server)) {
    return "Active";
  }
  return "Online";
};

const serverLoginText = (server: ClusterStatus): string => {
  const isLoggedIn = isUserLoggedInOnServer(server);
  if (isLoggedIn === null) {
    return "Unknown";
  }
  return isLoggedIn ? "Logged in" : "Logged out";
};

const serverLoginClass = (server: ClusterStatus): string => {
  const isLoggedIn = isUserLoggedInOnServer(server);
  if (isLoggedIn === null) {
    return "unknown";
  }
  return isLoggedIn ? "loggedIn" : "loggedOut";
};

const isServerClickable = (server: ClusterStatus): boolean => {
  if (
    !server.status ||
    switchingServerAddress.value === server.address ||
    isServerActive(server)
  ) {
    return false;
  }

  return true;
};

const leaderPosition = computed(() => {
  return servers.value.findIndex((server) => server.leader);
});

const statusText = computed(() => {
  switch (overallStatus.value) {
    case "green":
      return "Healthy";
    case "amber":
      return "Degraded";
    case "red":
      return "Unhealthy";
    default:
      return "Unknown";
  }
});
</script>

<template>
  <div
    class="cluster-status"
    @mouseenter="handleMouseEnter"
    @mouseleave="handleMouseLeave"
    @keydown.esc="closeDetails"
  >
    <button
      ref="toggleElement"
      type="button"
      class="cluster-toggle"
      :aria-expanded="showDetails"
      :aria-controls="showDetails ? detailsId : undefined"
      :title="`Cluster status: ${statusText} — connected to ${activeNodeLabel}`"
      @click="handleClick"
    >
      <FadeTransition>
        <div v-if="leaderPosition !== -1">
          <div class="connected-to">
            Connected to:
            <strong>
              {{ activeServer?.address ?? activeNodeLabel }}
              <PhFillCrownSimple
                v-if="activeServer?.leader"
                class="crown-icon"
                data-testid="active-server-crown-icon"
                aria-label="Connected leader server"
                title="Connected leader server"
              />
            </strong>
          </div>
        </div>
      </FadeTransition>
      <span
        class="status-indicator"
        :class="overallStatus"
        aria-hidden="true"
      />
      <!-- The colour alone is not enough: problems are also spelled out. -->
      <span
        class="status-text"
        :class="{ 'visually-hidden': overallStatus === 'green' }"
        data-testid="cluster-status-text"
      >
        Cluster {{ statusText.toLowerCase() }}
      </span>
    </button>

    <FadeTransition>
      <div v-if="showDetails" :id="detailsId" class="status-details-wrapper">
        <div class="status-details">
          <div v-if="isLoading" class="loading">Loading...</div>
          <div v-else-if="servers.length === 0" class="no-servers">
            No clusters found
          </div>
          <div v-else class="servers-list">
            <div
              v-for="server in servers"
              :key="server.address"
              class="server-item"
              :class="{
                offline: !server.status,
                active: isServerActive(server),
                connecting: switchingServerAddress === server.address,
                disabled: !isServerClickable(server),
              }"
              :title="`Server: ${server.address} \nNode status: ${serverStatusText(server)} \nLogin status: ${serverLoginText(server)}`"
              :role="isServerClickable(server) ? 'button' : undefined"
              :tabindex="isServerClickable(server) ? 0 : -1"
              @click.stop="
                isServerClickable(server) && handleServerClick(server)
              "
              @keydown.enter.stop.prevent="
                isServerClickable(server) && handleServerClick(server)
              "
              @keydown.space.stop.prevent="
                isServerClickable(server) && handleServerClick(server)
              "
            >
              <span class="server-address">{{ server.address }}</span>
              <PhFillCrownSimple
                v-if="server.leader"
                class="crown-icon"
                data-testid="crown-icon"
                aria-label="Leader server"
                title="Leader server"
              />
              <span
                class="server-status"
                :class="{
                  online:
                    server.status && switchingServerAddress !== server.address,
                  offline: !server.status,
                  connecting: switchingServerAddress === server.address,
                }"
                :title="`Node status: ${serverStatusText(server)}`"
              >
                <PhFillArrowClockwise
                  v-if="switchingServerAddress === server.address"
                  class="status-icon spinning"
                  aria-hidden="true"
                />
                <PhFillWifiSlash
                  v-else-if="!server.status"
                  class="status-icon"
                  aria-hidden="true"
                />
                <PhFillWifiHigh v-else class="status-icon" aria-hidden="true" />
                <span class="visually-hidden">{{
                  serverStatusText(server)
                }}</span>
              </span>
              <span
                class="server-login"
                :class="serverLoginClass(server)"
                :title="`Login status: ${serverLoginText(server)}`"
              >
                <FaUserCheck
                  v-if="serverLoginClass(server) === 'loggedIn'"
                  class="login-icon"
                  aria-hidden="true"
                />
                <FaUserXmark
                  v-else-if="serverLoginClass(server) === 'loggedOut'"
                  class="login-icon"
                  aria-hidden="true"
                />
                <PhFillQuestion v-else class="login-icon" aria-hidden="true" />
              </span>
            </div>
          </div>
        </div>
      </div>
    </FadeTransition>
  </div>
</template>

<style lang="less" scoped>
@import (reference) "@agdb-studio/design/src/styles/breakpoints.less";

.cluster-status {
  position: relative;
  display: inline-flex;
  align-items: center;
}

.cluster-toggle {
  display: inline-flex;
  align-items: center;
  gap: 0.6rem;
  padding: 0;
  border: 0;
  background: none;
  color: inherit;
  font: inherit;
  cursor: pointer;
}

.cluster-toggle:hover .status-indicator {
  transform: scale(1.2);
}

.status-text {
  font-size: 0.8rem;
  color: var(--color-text-muted);
  white-space: nowrap;
}
// Phones: the coloured dot only; the text stays for screen readers and in
// the details.
@media (max-width: @bp-sm-max) {
  .status-text:not(.visually-hidden) {
    position: absolute;
    width: 1px;
    height: 1px;
    margin: -1px;
    overflow: hidden;
    clip: rect(0, 0, 0, 0);
  }
}

.status-indicator {
  width: 1rem;
  height: 1rem;
  border-radius: 50%;
  border: 2px solid var(--color-background);
  transition: transform 0.3s ease;

  &.green {
    background-color: var(--success-color);
  }
  &.amber {
    background-color: var(--warning-color);
  }
  &.red {
    background-color: var(--error-color);
  }
  &.unknown {
    background-color: var(--color-border);
  }
}

.status-details-wrapper {
  position: absolute;
  top: calc(100% - 0.5rem);
  right: 0;
  z-index: var(--z-index-popover);
}

.status-details {
  background: var(--color-background);
  border: 1px solid var(--color-border);
  border-radius: 8px;
  padding: 0.75rem;
  min-width: 250px;
  box-shadow: 0 4px 12px var(--shadow-color);
  margin: 1rem 0 0 0;
}

.loading,
.no-servers {
  font-size: 0.8rem;
  color: var(--color-text-muted);
  padding-bottom: 0.5rem;
  margin-bottom: 0.5rem;
  border-bottom: 1px solid var(--color-border);

  strong {
    color: var(--color-text);
    word-break: break-all;
  }
}

.connected-to {
  font-size: 0.8rem;
  color: var(--color-text-muted);

  strong {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
    color: var(--color-text);
    font-family: monospace;
  }
}
.loading,
.no-servers {
  color: var(--color-text-muted);
  text-align: center;
  padding: 0.5rem 0;
}

.servers-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.server-item {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px;
  background: var(--color-background-soft);
  border-radius: 4px;
  font-size: 0.9rem;
  transition:
    background-color 0.2s ease,
    transform 0.2s ease;

  &:not(.disabled) {
    cursor: pointer;

    &:hover {
      background: color-mix(
        in srgb,
        var(--color-background-soft) 80%,
        var(--color-text) 20%
      );
      transform: translateY(-1px);
    }
  }

  &.active {
    outline: 1px solid var(--success-color);
  }

  &.connecting {
    opacity: 0.7;
  }

  &.offline {
    cursor: not-allowed;

    .server-status {
      color: var(--error-color);
    }
  }
}

.server-address {
  flex: 1;
  font-weight: 500;
}

.crown-icon {
  color: var(--crown-color);
}

.server-status {
  display: inline-flex;
  align-items: center;

  .status-icon {
    font-size: 0.9rem;
    color: var(--success-color);
  }

  &.offline .status-icon {
    color: var(--error-color);
  }

  &.connecting .status-icon {
    color: var(--warning-color);
  }
}

.spinning {
  animation: status-spin 1s linear infinite;
}

@keyframes status-spin {
  from {
    transform: rotate(0deg);
  }

  to {
    transform: rotate(360deg);
  }
}

.server-login {
  display: inline-flex;
  align-items: center;
  gap: 0.35rem;
  color: var(--color-text-muted);
  font-size: 0.8rem;

  .login-icon {
    font-size: 0.9rem;
    color: var(--color-border);
  }

  &.loggedIn {
    color: var(--success-color);

    .login-icon {
      color: var(--success-color);
    }
  }

  &.loggedOut {
    color: var(--error-color);

    .login-icon {
      color: var(--error-color);
    }
  }

  &.unknown {
    color: var(--color-text-muted);

    .login-icon {
      color: var(--color-border);
    }
  }
}
</style>
