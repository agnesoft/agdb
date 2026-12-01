<script lang="ts" setup>
import { onMounted, useTemplateRef } from "vue";
import { useRouter } from "vue-router";
import { ChPlus, LuUpload } from "@kalimahapps/vue-icons";
import { addNotification } from "@agdb-studio/notification/src/composables/notificationStore";
import useModal from "@agdb-studio/common/src/composables/modal/modal";
import LoadState from "@agdb-studio/common/src/components/load/LoadState.vue";
import { useLoader } from "@agdb-studio/common/src/composables/loader/loader";
import {
  adminMode,
  dashboardRoute,
  useDashboardStore,
  type DashboardKey,
} from "../composables/dashboardStore";
import { dashboardNameInput, modalInputValue } from "../utils/dashboardInputs";
import { readDashboardFile } from "../utils/dashboardExport";
import { errorMessage } from "@agdb-studio/api/src/apiError";
import type { DashboardDocument } from "../types";
import DashboardTable from "./DashboardTable.vue";

const store = useDashboardStore();
const { dashboards, mine, shared, publicOnly } = store;
const { openModal } = useModal();
const router = useRouter();

/** The server admin manages every user's dashboards in one table. */
const admin = adminMode();
const {
  loading,
  loaded,
  failed,
  run: load,
} = useLoader(() =>
  Promise.all(
    admin
      ? [store.fetchDashboards()]
      : [store.fetchDashboards(), store.fetchHome()],
  ),
);
onMounted(load);

const ownerInput = {
  input: {
    key: "owner",
    label: "Owner (username)",
    type: "text" as const,
    autofocus: true,
    required: true,
  },
};

/** Asks for the new dashboard's name (and owner) and creates it. */
const openCreate = (
  header: string,
  name: string,
  createWith: (name: string, owner?: string) => Promise<DashboardKey>,
) =>
  openModal({
    header,
    content: admin
      ? [ownerInput, dashboardNameInput(name, false)]
      : [dashboardNameInput(name)],
    onConfirm: async () => {
      const owner = admin ? modalInputValue("owner") : undefined;
      // The admin creates for a user: without one, nothing is created.
      if (owner === "") return false;
      const key = await createWith(modalInputValue("name"), owner);
      await router.push(dashboardRoute(key));
      return true;
    },
  });

const create = () => openCreate("New dashboard", "", store.createDashboard);

const fileInput = useTemplateRef<HTMLInputElement>("fileInput");

/** Creates a dashboard from an exported dashboard file. */
const importFile = async () => {
  const input = fileInput.value;
  const file = input?.files?.[0];
  if (!input || !file) return;
  // The same file can be picked again.
  input.value = "";
  let imported: { name?: string; document: DashboardDocument };
  try {
    imported = readDashboardFile(await file.text());
  } catch (error) {
    addNotification({
      type: "error",
      title: "Import failed",
      message: errorMessage(error),
    });
    return;
  }
  openCreate("Import dashboard", imported.name ?? "", (name, owner) =>
    store.createDashboard(name, owner, imported.document),
  );
};
</script>

<template>
  <div class="dashboard-list">
    <header class="toolbar">
      <h2>Dashboards</h2>
      <div class="buttons">
        <button
          type="button"
          class="button"
          title="Create a dashboard from an exported dashboard file"
          data-testid="dashboard-import"
          @click="fileInput?.click()"
        >
          <LuUpload /> Import
        </button>
        <input
          ref="fileInput"
          type="file"
          accept=".json,application/json"
          hidden
          data-testid="dashboard-import-file"
          @change="importFile"
        />
        <button
          type="button"
          class="button button-success"
          data-testid="dashboard-create"
          @click="create"
        >
          <ChPlus /> New dashboard
        </button>
      </div>
    </header>
    <LoadState
      :loading="loading"
      :loaded="loaded"
      :failed="failed"
      what="dashboards"
      @retry="load"
    >
      <DashboardTable
        v-if="admin"
        title="All dashboards"
        :dashboards="dashboards"
        data-testid="dashboards-all"
      >
        <template #empty>
          <p class="empty" data-testid="dashboards-empty">No dashboards yet.</p>
        </template>
      </DashboardTable>
      <template v-else>
        <DashboardTable
          title="My dashboards"
          :dashboards="mine"
          data-testid="dashboards-mine"
        >
          <template #empty>
            <p class="empty" data-testid="dashboards-empty">
              No dashboards yet. Create one, or pin a query from the query page.
            </p>
          </template>
        </DashboardTable>
        <DashboardTable
          v-if="shared.length"
          title="Shared with me"
          :dashboards="shared"
          data-testid="dashboards-shared"
        />
        <DashboardTable
          v-if="publicOnly.length"
          title="Public"
          :dashboards="publicOnly"
          data-testid="dashboards-public"
        />
      </template>
    </LoadState>
  </div>
</template>

<style lang="less" scoped>
.dashboard-list {
  max-width: 800px;
  width: 100%;
  margin: 0 auto;
}
.toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  .buttons {
    display: flex;
    gap: 0.5rem;
  }
  .button {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
  }
}
.empty {
  color: var(--color-text-muted);
  text-align: center;
}
</style>
