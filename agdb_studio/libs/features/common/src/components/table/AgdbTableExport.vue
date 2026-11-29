<script lang="ts" setup>
import { computed } from "vue";
import {
  LuFileJson,
  LuFileSpreadsheet,
  LuPrinter,
} from "@kalimahapps/vue-icons";
import ExportMenu from "../export/ExportMenu.vue";
import {
  tableToCsv,
  tableToRecords,
} from "../../composables/table/tableExport";
import { printElement } from "../../composables/print/print";
import {
  CSV_MIME,
  downloadFile,
  downloadJson,
} from "../../utils/export/download";
import { exportFileName } from "../../utils/export/fileName";
import type { ExportItem } from "../../utils/export/types";

const props = defineProps<{
  /** The table (its name) exported as shown: filtered and sorted. */
  table: symbol | string;
  /** The parts of the file names, e.g. `["databases"]`. */
  fileName: string[];
  /** What the print shows; the whole page without it. */
  printTarget?: HTMLElement | null;
}>();

const items = computed<ExportItem[]>(() => [
  {
    key: "csv",
    label: "CSV",
    icon: LuFileSpreadsheet,
    run: () =>
      downloadFile(
        exportFileName(props.fileName, "csv"),
        tableToCsv(props.table),
        CSV_MIME,
      ),
  },
  {
    key: "json",
    label: "JSON",
    icon: LuFileJson,
    run: () =>
      downloadJson(
        exportFileName(props.fileName, "json"),
        tableToRecords(props.table),
      ),
  },
  {
    key: "print",
    label: "Print…",
    icon: LuPrinter,
    run: () => void printElement(props.printTarget),
  },
]);
</script>

<template>
  <ExportMenu :items="items" compact test-id="table-export" />
</template>
