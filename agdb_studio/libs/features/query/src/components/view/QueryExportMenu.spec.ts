import { beforeEach, describe, expect, it, vi } from "vitest";
import { mount } from "@vue/test-utils";
import QueryExportMenu from "./QueryExportMenu.vue";
import { useQueryStore } from "../../composables/queryStore";

const { downloadFile, downloadJson } = vi.hoisted(() => ({
  downloadFile: vi.fn(),
  downloadJson: vi.fn(),
}));
vi.mock("@agdb-studio/common/src/utils/export/download", async (original) => ({
  ...(await original<object>()),
  downloadFile,
  downloadJson,
}));

const store = useQueryStore();

const mountMenu = (queryId?: string) =>
  mount(QueryExportMenu, { props: { owner: "alice", db: "db1", queryId } });

const open = async (wrapper: ReturnType<typeof mountMenu>) => {
  await wrapper.find("[data-testid=query-export-menu]").trigger("click");
};

describe("QueryExportMenu", () => {
  beforeEach(() => {
    downloadFile.mockClear();
    downloadJson.mockClear();
    store.deleteQuery("q-export");
    store.addQuery({ id: "q-export" });
  });

  it("disables the items when the query has no steps", async () => {
    const wrapper = mountMenu("q-export");
    await open(wrapper);
    const json = wrapper.find("[data-testid=query-export-json]");
    expect(json.attributes("disabled")).toBeDefined();
    const missing = mountMenu();
    await open(missing);
    expect(
      missing.find("[data-testid=query-export-rust]").attributes("disabled"),
    ).toBeDefined();
  });

  it("downloads the query as JSON and Rust", async () => {
    store.setQueryRows("q-export", "exec", [
      [{ type: "select" }, { type: "select.node_count" }],
    ]);
    const wrapper = mountMenu("q-export");
    await open(wrapper);
    await wrapper.find("[data-testid=query-export-json]").trigger("click");
    expect(downloadJson).toHaveBeenCalledWith(
      expect.stringMatching(/^alice-db1-query-.*\.json$/),
      expect.objectContaining({
        owner: "alice",
        db: "db1",
        rows: { exec: ["select().node_count()"] },
      }),
    );
    await open(wrapper);
    await wrapper.find("[data-testid=query-export-rust]").trigger("click");
    expect(downloadFile).toHaveBeenCalledWith(
      expect.stringMatching(/^alice-db1-query-.*\.rs$/),
      expect.stringContaining(
        "pub fn exec() -> Vec<QueryType> {\n    vec![\n        QueryBuilder::select().node_count().query().into(),",
      ),
      expect.stringContaining("text/plain"),
    );
  });
});
