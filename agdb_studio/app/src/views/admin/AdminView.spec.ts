import { vi, describe, it, beforeEach, expect } from "vitest";
import AdminView from "./AdminView.vue";
import { shallowMount, flushPromises } from "@vue/test-utils";
import type { AdminStatus, ClusterStatus } from "@agnesoft/agdb_api";
import { ref } from "vue";

const mockAdminStatus: AdminStatus = {
  dbs: 5,
  log_level: "info",
  logged_in_users: 3,
  memory: 268435456,
  size: 1073741824,
  uptime: 90061,
  users: 10,
};

const mockServers: ClusterStatus[] = [
  {
    address: "server1:8080",
    status: true,
    leader: true,
    executed_index: 42,
    resync: false,
  },
  {
    address: "server2:8080",
    status: true,
    leader: false,
    executed_index: 42,
    resync: false,
  },
  {
    address: "server3:8080",
    status: false,
    leader: false,
    executed_index: 38,
    resync: true,
  },
];

const mockFetchAdminStatus = vi.fn();
const mockFetchClusterStatus = vi.fn();
const mockSetLogLevel = vi.fn();

const mockAdminStatusRef = ref<AdminStatus | null>(mockAdminStatus);
const mockAdminLoadingRef = ref(false);
const mockSettingLogLevelRef = ref(false);
const mockServersRef = ref<ClusterStatus[]>(mockServers);
const mockClusterLoadingRef = ref(false);
const mockClusterFailedRef = ref(false);
const mockClusterUpdatedRef = ref<Date | null>(new Date());

vi.mock("@/composables/adminStatus", () => ({
  useAdminStatus: () => ({
    status: mockAdminStatusRef,
    isLoading: mockAdminLoadingRef,
    isSettingLogLevel: mockSettingLogLevelRef,
    lastUpdated: ref(new Date()),
    fetchStatus: mockFetchAdminStatus,
    setLogLevel: mockSetLogLevel,
    startPolling: vi.fn(),
    stopPolling: vi.fn(),
  }),
}));

vi.mock("@agdb-studio/cluster/src/composables/clusterStatus", () => ({
  useClusterStatus: () => ({
    servers: mockServersRef,
    overallStatus: ref("green"),
    isLoading: mockClusterLoadingRef,
    failed: mockClusterFailedRef,
    lastUpdated: mockClusterUpdatedRef,
    switchingServerAddress: ref(null),
    loggedInByServerAddress: ref({}),
    activeServer: ref(undefined),
    activeNodeLabel: ref(":8080"),
    isServerActive: vi.fn(),
    isUserLoggedInOnServer: vi.fn(),
    switchToServer: vi.fn(),
    fetchStatus: mockFetchClusterStatus,
    startPolling: vi.fn(),
    stopPolling: vi.fn(),
  }),
}));

vi.mock("@agdb-studio/utils/src/format/format", () => ({
  formatBytes: (bytes: number) => `${bytes} bytes`,
  formatUptime: (seconds: number) => `${seconds}s`,
}));

/** Stubs all but the load states, which show their content. */
const SHALLOW = { global: { stubs: { LoadState: false } } };

describe("AdminView", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockAdminStatusRef.value = mockAdminStatus;
    mockAdminLoadingRef.value = false;
    mockSettingLogLevelRef.value = false;
    mockServersRef.value = mockServers;
    mockClusterLoadingRef.value = false;
    mockClusterFailedRef.value = false;
    mockClusterUpdatedRef.value = new Date();
  });

  it("renders server status fields", () => {
    const wrapper = shallowMount(AdminView, SHALLOW);

    expect(wrapper.find("[data-testid='stat-dbs']").text()).toBe("5");
    expect(wrapper.find("[data-testid='stat-users']").text()).toBe("10");
    expect(wrapper.find("[data-testid='stat-logged-in']").text()).toBe("3");
    const select = wrapper.find<HTMLSelectElement>(
      "[data-testid='log-level-select']",
    );
    expect(select.element.value).toBe("info");
    expect(wrapper.find("[data-testid='stat-memory']").text()).toBe(
      "268435456 bytes",
    );
    expect(wrapper.find("[data-testid='stat-size']").text()).toBe(
      "1073741824 bytes",
    );
    expect(wrapper.find("[data-testid='stat-uptime']").text()).toBe("90061s");
  });

  it("renders cluster node table", () => {
    const wrapper = shallowMount(AdminView, SHALLOW);

    const rows = wrapper.findAll("tbody tr");
    expect(rows).toHaveLength(3);
    expect(rows[0]!.text()).toContain("server1:8080");
    expect(rows[0]!.text()).toContain("Connected");
    expect(rows[1]!.text()).toContain("server2:8080");
    expect(rows[2]!.text()).toContain("Disconnected");
    expect(rows[2]!.text()).toContain("Resyncing");
  });

  it("shows spinner while admin status is loading", () => {
    mockAdminLoadingRef.value = true;
    mockAdminStatusRef.value = null;

    const wrapper = shallowMount(AdminView, SHALLOW);

    expect(wrapper.find("[data-testid='server-status']").exists()).toBe(false);
    expect(wrapper.findComponent({ name: "SpinnerIcon" }).exists()).toBe(true);
    expect(wrapper.find("[data-testid='load-error']").exists()).toBe(false);
  });

  it("tells when the admin status or the cluster nodes fail to load", async () => {
    mockAdminStatusRef.value = null;
    mockClusterFailedRef.value = true;
    mockFetchAdminStatus.mockResolvedValue(undefined);
    mockFetchClusterStatus.mockResolvedValue(undefined);

    const wrapper = shallowMount(AdminView, SHALLOW);

    const errors = wrapper.findAll("[data-testid='load-error']");
    expect(errors.map((e) => e.find("span").text())).toEqual([
      "Could not load the server status.",
      "Could not load the cluster nodes.",
    ]);
    expect(wrapper.find("[data-testid='no-cluster']").exists()).toBe(false);
    await errors[1]!.find("[data-testid='load-retry']").trigger("click");
    expect(mockFetchAdminStatus).toHaveBeenCalled();
    expect(mockFetchClusterStatus).toHaveBeenCalled();
  });

  it("keeps the cluster nodes on screen while they are refreshed", () => {
    mockClusterLoadingRef.value = true;
    const wrapper = shallowMount(AdminView, SHALLOW);
    expect(wrapper.findAll("tbody tr")).toHaveLength(3);

    mockClusterUpdatedRef.value = null;
    const first = shallowMount(AdminView, SHALLOW);
    expect(first.find("tbody").exists()).toBe(false);
  });

  it("shows empty text when no cluster nodes", () => {
    mockServersRef.value = [];

    const wrapper = shallowMount(AdminView, SHALLOW);

    expect(wrapper.find("[data-testid='no-cluster']").exists()).toBe(true);
  });

  it("calls both fetch functions on refresh", async () => {
    mockFetchAdminStatus.mockResolvedValue(undefined);
    mockFetchClusterStatus.mockResolvedValue(undefined);

    const wrapper = shallowMount(AdminView, SHALLOW);
    await wrapper.find("[data-testid='refresh-button']").trigger("click");

    expect(mockFetchAdminStatus).toHaveBeenCalled();
    expect(mockFetchClusterStatus).toHaveBeenCalled();
  });

  it("disables refresh button while refreshing", async () => {
    let resolveAdmin!: () => void;
    mockFetchAdminStatus.mockReturnValue(
      new Promise<void>((r) => {
        resolveAdmin = r;
      }),
    );
    mockFetchClusterStatus.mockResolvedValue(undefined);

    const wrapper = shallowMount(AdminView, SHALLOW);
    const btn = wrapper.find("[data-testid='refresh-button']");

    btn.trigger("click");
    await wrapper.vm.$nextTick();
    expect((btn.element as HTMLButtonElement).disabled).toBe(true);
    // Both sections dim until the refresh is done.
    expect(wrapper.findAll(".load-content.refreshing")).toHaveLength(2);

    resolveAdmin();
    await flushPromises();
    expect((btn.element as HTMLButtonElement).disabled).toBe(false);
  });

  it("completes refresh even if one fetch rejects", async () => {
    mockFetchAdminStatus.mockRejectedValue(new Error("fail"));
    mockFetchClusterStatus.mockResolvedValue(undefined);

    const wrapper = shallowMount(AdminView, SHALLOW);
    const btn = wrapper.find("[data-testid='refresh-button']");

    await btn.trigger("click");
    await wrapper.vm.$nextTick();

    expect(mockFetchClusterStatus).toHaveBeenCalled();
    expect((btn.element as HTMLButtonElement).disabled).toBe(false);
  });

  it("renders log level select with all options", () => {
    const wrapper = shallowMount(AdminView, SHALLOW);
    const options = wrapper.findAll("[data-testid='log-level-select'] option");
    expect(options.map((o) => o.text())).toEqual([
      "off",
      "error",
      "warn",
      "info",
      "debug",
      "trace",
    ]);
  });

  it("calls setLogLevel when log level select changes", async () => {
    const wrapper = shallowMount(AdminView, SHALLOW);
    const select = wrapper.find<HTMLSelectElement>(
      "[data-testid='log-level-select']",
    );

    select.element.value = "debug";
    await select.trigger("change");

    expect(mockSetLogLevel).toHaveBeenCalledWith("debug");
  });

  it("disables log level select while setting log level", () => {
    mockSettingLogLevelRef.value = true;

    const wrapper = shallowMount(AdminView, SHALLOW);
    const select = wrapper.find<HTMLSelectElement>(
      "[data-testid='log-level-select']",
    );

    expect(select.element.disabled).toBe(true);
  });
});
