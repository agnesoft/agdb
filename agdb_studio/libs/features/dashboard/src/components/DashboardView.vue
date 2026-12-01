<script lang="ts" setup>
import {
  computed,
  onMounted,
  onUnmounted,
  ref,
  useTemplateRef,
  watch,
} from "vue";
import { onBeforeRouteLeave, onBeforeRouteUpdate } from "vue-router";
import { useEventListener } from "@vueuse/core";
import {
  ChPlus,
  LuFileCode,
  LuFileJson,
  LuPrinter,
  MdRefresh,
} from "@kalimahapps/vue-icons";
import ExportMenu from "@agdb-studio/common/src/components/export/ExportMenu.vue";
import { printElement } from "@agdb-studio/common/src/composables/print/print";
import { downloadJson } from "@agdb-studio/common/src/utils/export/download";
import { exportFileName } from "@agdb-studio/common/src/utils/export/fileName";
import type { ExportItem } from "@agdb-studio/common/src/utils/export/types";
import useModal from "@agdb-studio/common/src/composables/modal/modal";
import SpinnerIcon from "@agdb-studio/design/src/components/icons/SpinnerIcon.vue";
import { useDbStore } from "@agdb-studio/db/src/composables/dbStore";
import { useAuth } from "@agdb-studio/auth/src/auth";
import {
  adminMode,
  canEdit,
  dashboardLabel,
  useDashboardStore,
  type RemovedWidget,
} from "../composables/dashboardStore";
import {
  NewerDashboardError,
  createWidget,
  orderedWidgets,
} from "../utils/dashboardDocument";
import { dashboardData, dashboardFile } from "../utils/dashboardExport";
import { getWidgetResults } from "../composables/widgetQuery";
import type { Widget } from "../types";
import DashboardWidget from "./DashboardWidget.vue";
import WidgetEditor from "./WidgetEditor.vue";

const props = defineProps<{ owner: string; name: string }>();

const store = useDashboardStore();
const { current, dirty, saving, saveFailed } = store;
const { fetchDatabases } = useDbStore();

const loading = ref(true);
/** Why the dashboard could not be loaded, if it could not. */
const failed = ref<string>();
const refreshKey = ref(0);

/** The last removed widget, offered back for a while. */
const removed = ref<RemovedWidget>();
const UNDO_MS = 8000;
let undoTimer: ReturnType<typeof setTimeout> | undefined;
const clearUndo = () => {
  clearTimeout(undoTimer);
  removed.value = undefined;
};
onUnmounted(clearUndo);

let loadRun = 0;
/** The dashboard this view opened, closed again when the view goes away. */
let opened: typeof current.value;
const load = async () => {
  // Only the latest load (e.g. after quick name changes) updates the page.
  const run = ++loadRun;
  loading.value = true;
  failed.value = undefined;
  clearUndo();
  try {
    await store.loadDashboard({ owner: props.owner, name: props.name });
    if (run === loadRun) opened = current.value;
  } catch (error) {
    if (run !== loadRun) return;
    // The API error interceptor shows a notification for request errors.
    failed.value =
      error instanceof NewerDashboardError
        ? error.message
        : "The dashboard could not be loaded.";
  } finally {
    if (run === loadRun) loading.value = false;
  }
};

onMounted(load);
watch(() => [props.owner, props.name], load);

/**
 * Edits save at once; only those whose save failed would be lost, and the
 * open widget editor's until it is done. A running save is waited for, so
 * its failure is not missed after leaving.
 */
const { askConfirm } = useModal();
const widgetEditor = useTemplateRef("widgetEditor");
/** An open widget editor has edits that are not saved yet. */
const editorChanged = () => !!widgetEditor.value?.hasChanges();
const { isLoggedIn } = useAuth();
const confirmDiscard = async () => {
  // After the session ended the edits cannot be saved anyway, and the
  // way to the login page must stay open.
  if (!isLoggedIn.value) return true;
  await store.settleSaves();
  const editing = editorChanged();
  return (
    (!saveFailed.value && !editing) ||
    askConfirm({
      header: "Discard unsaved changes?",
      content: [
        {
          paragraph: [
            {
              text: editing
                ? "The changes to the open widget are not saved."
                : "Some dashboard changes could not be saved.",
            },
          ],
        },
      ],
      danger: true,
      confirmText: "Discard changes",
    })
  );
};

onBeforeRouteLeave(confirmDiscard);
// Closed on unmount, not when leaving: a navigation that ends on this same
// dashboard (e.g. the logo's start page redirecting to the home dashboard)
// keeps the view without loading it again.
onUnmounted(() => {
  if (opened && current.value === opened) store.closeDashboard();
});
// Switching to another dashboard reuses this component.
onBeforeRouteUpdate((to, from) =>
  to.params.owner === from.params.owner && to.params.name === from.params.name
    ? true
    : confirmDiscard(),
);
useEventListener(window, "beforeunload", (event: BeforeUnloadEvent) => {
  if (dirty.value || editorChanged()) event.preventDefault();
});

const ensureDatabases = async () => {
  try {
    await fetchDatabases();
  } catch {
    // The editor still lets the widget keep its current database.
  }
};

/** The widget open in the editor; `adding` when it is not on the dashboard yet. */
const editor = ref<{ widget: Widget; adding: boolean }>();

const addWidget = async () => {
  await ensureDatabases();
  editor.value = { widget: createWidget({ owner: "", db: "" }), adding: true };
};

const editWidget = async (widget: Widget) => {
  await ensureDatabases();
  editor.value = { widget, adding: false };
};

const finishEditing = (widget: Widget, adding: boolean) => {
  if (adding) store.addWidget(widget);
  else store.updateWidget(widget);
  editor.value = undefined;
};

/** Read-only users see the widgets but cannot change them. */
const editable = computed(() => !!current.value && canEdit(current.value.role));

const placed = computed(() =>
  current.value ? orderedWidgets(current.value.document) : [],
);

const removeWidget = (id: string) => {
  clearUndo();
  removed.value = store.removeWidget(id);
  undoTimer = setTimeout(clearUndo, UNDO_MS);
};

const undoRemove = (widget: RemovedWidget) => {
  store.restoreWidget(widget);
  clearUndo();
};

const view = useTemplateRef<HTMLElement>("view");
const fileParts = () => [props.owner, props.name];

const exportItems = computed<ExportItem[]>(() => {
  const open = current.value;
  const disabled = !open;
  return [
    {
      key: "file",
      label: "Dashboard file",
      title: "The widgets and layout, to import as a new dashboard",
      icon: LuFileCode,
      disabled,
      run: () =>
        /* v8 ignore next -- @preserve: disabled without a dashboard */
        open &&
        downloadJson(
          exportFileName([...fileParts(), "dashboard"], "json"),
          dashboardFile(open, open.document),
        ),
    },
    {
      key: "data",
      label: "All data (JSON)",
      title: "The results each widget shows",
      icon: LuFileJson,
      disabled,
      run: () =>
        /* v8 ignore next -- @preserve: disabled without a dashboard */
        open &&
        downloadJson(
          exportFileName([...fileParts(), "data"], "json"),
          dashboardData(open, open.document, getWidgetResults),
        ),
    },
    {
      key: "print",
      label: "Print…",
      icon: LuPrinter,
      disabled,
      run: () => void printElement(view.value),
    },
  ];
});
</script>

<template>
  <div ref="view" class="dashboard-view">
    <header class="toolbar">
      <h2>{{ dashboardLabel({ owner, name }) }}</h2>
      <span
        v-if="current && !editable"
        class="badge"
        title="You can view this dashboard but not change it"
        data-testid="dashboard-read-only"
      >
        Read only
      </span>
      <span
        v-if="current?.public"
        class="badge"
        title="All users can view this dashboard"
        data-testid="dashboard-public-badge"
      >
        Public
      </span>
      <span
        v-if="current && adminMode()"
        class="badge"
        title="Viewed as the server admin: widgets run their queries with admin access to every database"
        data-testid="dashboard-admin-badge"
      >
        Admin access
      </span>
      <span
        v-if="removed"
        class="status"
        role="status"
        data-testid="dashboard-removed"
      >
        Removed "{{ removed.widget.title || "Untitled" }}"
        <button
          type="button"
          class="link"
          data-testid="dashboard-undo"
          @click="undoRemove(removed)"
        >
          Undo
        </button>
      </span>
      <span
        v-if="saveFailed"
        class="status unsaved"
        role="alert"
        data-testid="dashboard-unsaved"
      >
        Changes not saved
        <button
          type="button"
          class="link"
          data-testid="dashboard-retry"
          :disabled="saving"
          @click="store.saveDashboard"
        >
          Retry
        </button>
      </span>
      <span
        v-else-if="saving"
        class="status"
        role="status"
        data-testid="dashboard-saving"
      >
        Saving…
      </span>
      <div class="buttons no-print">
        <ExportMenu :items="exportItems" test-id="dashboard-export" />
        <button
          type="button"
          class="button"
          title="Refresh all widgets"
          data-testid="dashboard-refresh"
          @click="refreshKey++"
        >
          <MdRefresh /> Refresh
        </button>
        <button
          v-if="editable || !current"
          type="button"
          class="button"
          data-testid="dashboard-add-widget"
          :disabled="!current"
          @click="addWidget"
        >
          <ChPlus /> Add widget
        </button>
      </div>
    </header>

    <SpinnerIcon v-if="loading" />
    <p v-else-if="failed" class="empty" data-testid="dashboard-failed">
      {{ failed }}
    </p>
    <p v-else-if="!placed.length" class="empty" data-testid="dashboard-empty">
      This dashboard has no widgets yet.
      <template v-if="editable"
        >Click "Add widget", or pin a query from the query page.</template
      >
    </p>
    <div v-else class="grid" data-testid="dashboard-grid">
      <DashboardWidget
        v-for="({ widget, layout }, index) of placed"
        :key="widget.id"
        :widget="widget"
        :size="layout"
        :first="index === 0"
        :last="index === placed.length - 1"
        :refresh-key="refreshKey"
        :read-only="!editable"
        @edit="editWidget(widget)"
        @remove="removeWidget(widget.id)"
        @move="(delta) => store.moveWidget(widget.id, delta)"
        @resize="(size) => store.resizeWidget(widget.id, size)"
        @update="store.updateWidget"
      />
    </div>
    <WidgetEditor
      v-if="editor"
      ref="widgetEditor"
      :key="editor.widget.id"
      :widget="editor.widget"
      :header="editor.adding ? 'Add widget' : 'Edit widget'"
      @done="finishEditing($event, editor.adding)"
      @cancel="editor = undefined"
    />
  </div>
</template>

<style lang="less" scoped>
@import (reference) "@agdb-studio/design/src/styles/breakpoints.less";

.dashboard-view {
  display: flex;
  flex-direction: column;
  gap: 1rem;
  width: 100%;
}
.toolbar {
  display: flex;
  align-items: center;
  gap: 1rem;
  h2 {
    margin: 0;
  }
  .buttons {
    margin-left: auto;
    display: flex;
    gap: 0.5rem;
  }
  .button {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
  }
}
.badge {
  color: var(--color-text-muted);
  font-size: 0.8rem;
  border: 1px solid var(--color-border);
  border-radius: 0.25rem;
  padding: 0 0.35rem;
}
.status {
  display: inline-flex;
  align-items: center;
  gap: 0.5rem;
  font-size: 0.85rem;
  color: var(--color-text-muted);
  &.unsaved {
    color: var(--warning-color);
  }
}
.link {
  padding: 0;
  border: none;
  background: none;
  color: var(--color-text);
  font: inherit;
  text-decoration: underline;
  cursor: pointer;
  &:disabled {
    opacity: 0.5;
    cursor: default;
  }
}
.empty {
  color: var(--color-text-muted);
  text-align: center;
}
.grid {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  grid-auto-rows: 16rem;
  gap: 0.5rem;
}
@media print {
  .status {
    display: none;
  }
  .grid {
    gap: 0.25rem;
  }
}
// Tablets: two columns, wider widgets fill a row.
@media screen and (min-width: @bp-md) and (max-width: @bp-lg-max) {
  .grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
    :deep(.dashboard-widget:is([data-cols="3"], [data-cols="4"])) {
      grid-column: span 2 !important;
    }
  }
}
// Phones: one column; the widgets keep their height.
@media screen and (max-width: @bp-md-max) {
  .grid {
    grid-template-columns: minmax(0, 1fr);
    :deep(.dashboard-widget) {
      grid-column: auto !important;
    }
  }
}
</style>
