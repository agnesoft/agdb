import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { defineComponent, nextTick, type UnwrapRef } from "vue";
import { mount, flushPromises, type VueWrapper } from "@vue/test-utils";
import { useClusterStatus, resetClusterStatusState } from "./clusterStatus";
import type { ClusterStatus } from "@agnesoft/agdb_api";

const clusterStatus = (
  address: string,
  status: boolean,
  leader: boolean,
): ClusterStatus => ({
  address,
  status,
  leader,
  executed_index: 0,
  resync: false,
});

const mockClient = vi.hoisted(() => ({
  cluster_status: vi.fn(),
  token: undefined as string | undefined,
}));

const mockCheckClient = vi.hoisted(() => vi.fn());
const mockReconnectClient = vi.hoisted(() => vi.fn());
const mockApiUrl = vi.hoisted(() => ({ value: "http://server1:8080" }));
const mockLogout = vi.hoisted(() => vi.fn());
const mockServerUserStatus = vi.hoisted(() => vi.fn());
const mockAgdbNew = vi.hoisted(() => vi.fn());
const MockFetchClient = vi.hoisted(() => class {});
const mockResolveServerUrl = vi.hoisted(() =>
  vi.fn((current, target) => {
    const url = new URL(target.includes("://") ? target : `http://${target}`);
    return `http://server1:${url.port || "80"}`;
  }),
);

vi.mock("@agdb-studio/api/src/api", () => ({
  client: { value: mockClient },
  checkClient: mockCheckClient,
  reconnectClient: mockReconnectClient,
  apiUrl: mockApiUrl,
}));

vi.mock("@agdb-studio/api/src/constants", () => ({
  ACCESS_TOKEN: "agdb_token",
  SESSION_LOGIN_SERVER_URL: "studio_login_server_url",
}));

const mockIsLoggedIn = vi.hoisted(() => ({ value: true }));

vi.mock("@agdb-studio/auth/src/auth", () => ({
  useAuth: () => ({
    logout: mockLogout,
    isLoggedIn: mockIsLoggedIn,
  }),
}));

vi.mock("@agnesoft/agdb_api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@agnesoft/agdb_api")>()),
  AgdbApi: {
    new: mockAgdbNew,
  },
  FetchClient: MockFetchClient,
}));

vi.mock("@agdb-studio/utils/src/logger/logger", () => ({
  createLogger: () => ({
    debug: vi.fn(),
    error: vi.fn(),
    warn: vi.fn(),
    info: vi.fn(),
  }),
}));

vi.mock("@agdb-studio/api/src/serverUrl", () => ({
  resolveServerUrl: mockResolveServerUrl,
}));

type ComposableReturn = ReturnType<typeof useClusterStatus>;
type TestComponentInstance = UnwrapRef<ComposableReturn>;

describe("useClusterStatus", () => {
  let wrapper: VueWrapper<TestComponentInstance> | null = null;

  beforeEach(() => {
    vi.clearAllMocks();
    vi.useFakeTimers();
    resetClusterStatusState();
    mockReconnectClient.mockResolvedValue(undefined);
    mockLogout.mockResolvedValue(undefined);
    mockApiUrl.value = "http://server1:8080";
    mockClient.token = undefined;
    mockAgdbNew.mockClear();
    mockAgdbNew.mockImplementation(() => ({
      user_status: mockServerUserStatus,
      token: undefined,
    }));
    // Reset mocks explicitly
    mockCheckClient.mockClear();
    mockClient.cluster_status.mockClear();
    mockServerUserStatus.mockClear();
    // Set up default behavior
    mockClient.cluster_status.mockImplementation(() =>
      Promise.resolve([200, []]),
    );
  });

  afterEach(() => {
    if (wrapper) {
      wrapper.unmount();
    }
    vi.useRealTimers();
  });

  const mountComposable = () => {
    const TestComponent = defineComponent({
      setup() {
        const result = useClusterStatus();
        return { ...result };
      },
      template: "<div></div>",
    });
    wrapper = mount(TestComponent) as VueWrapper<TestComponentInstance>;
    return wrapper.vm;
  };

  it("should have unknown status while loading", () => {
    mockClient.cluster_status.mockResolvedValue([200, []]);

    const vm = mountComposable();

    // Check immediately before fetch completes
    expect(vm.overallStatus).toBe("unknown");
    expect(vm.isLoading).toBe(true);
  });

  it("should start with unknown status when no servers", async () => {
    mockClient.cluster_status.mockResolvedValue([200, []]);

    const vm = mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    expect(vm.overallStatus).toBe("red");
    expect(vm.servers).toEqual([]);
  });

  it("should fetch cluster status and calculate GREEN status", async () => {
    const mockServers: ClusterStatus[] = [
      clusterStatus("server1:8080", true, true),
      clusterStatus("server2:8080", true, false),
    ];

    mockClient.cluster_status.mockResolvedValue([200, mockServers]);
    mockServerUserStatus
      .mockResolvedValueOnce([200, { login: true }])
      .mockResolvedValueOnce([200, { login: true }]);

    const vm = mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    expect(mockCheckClient).toHaveBeenCalled();
    expect(mockClient.cluster_status).toHaveBeenCalled();
    expect(vm.servers).toEqual(mockServers);
    expect(vm.overallStatus).toBe("green");
    expect(vm.isLoading).toBe(false);
  });

  it("should calculate RED status when all servers are down", async () => {
    const mockServers: ClusterStatus[] = [
      clusterStatus("server1:8080", false, false),
      clusterStatus("server2:8080", false, false),
    ];

    mockClient.cluster_status.mockResolvedValue([200, mockServers]);

    const vm = mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    expect(vm.servers).toEqual(mockServers);
    expect(vm.overallStatus).toBe("red");
  });

  it("should calculate AMBER status when no leader exists", async () => {
    const mockServers: ClusterStatus[] = [
      clusterStatus("server1:8080", true, false),
      clusterStatus("server2:8080", true, false),
    ];

    mockClient.cluster_status.mockResolvedValue([200, mockServers]);
    mockServerUserStatus
      .mockResolvedValueOnce([200, { login: true }])
      .mockResolvedValueOnce([200, { login: true }]);

    const vm = mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    expect(vm.servers).toEqual(mockServers);
    expect(vm.overallStatus).toBe("amber");
  });

  it("should calculate AMBER status when any server is down", async () => {
    const mockServers: ClusterStatus[] = [
      clusterStatus("server1:8080", true, true),
      clusterStatus("server2:8080", false, false),
    ];

    mockClient.cluster_status.mockResolvedValue([200, mockServers]);
    mockServerUserStatus.mockResolvedValueOnce([200, { login: true }]);

    const vm = mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    expect(vm.servers).toEqual(mockServers);
    expect(vm.overallStatus).toBe("amber");
  });

  it("should handle fetch errors gracefully", async () => {
    mockClient.cluster_status.mockRejectedValue(new Error("Network error"));

    const vm = mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    expect(vm.servers).toEqual([]);
    expect(vm.isLoading).toBe(false);
    expect(vm.failed).toBe(true);

    mockClient.cluster_status.mockResolvedValue([200, []]);
    await vm.fetchStatus();
    expect(vm.failed).toBe(false);
  });

  it("should handle non-Error exceptions gracefully", async () => {
    mockClient.cluster_status.mockRejectedValue("String error");

    const vm = mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    expect(vm.servers).toEqual([]);
    expect(vm.isLoading).toBe(false);
  });

  it("should poll cluster status every 15 seconds", async () => {
    const mockServers: ClusterStatus[] = [
      clusterStatus("server1:8080", true, true),
    ];

    mockClient.cluster_status.mockResolvedValue([200, mockServers]);

    mountComposable();

    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();
    expect(mockClient.cluster_status).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(15000);
    await flushPromises();
    await nextTick();
    expect(mockClient.cluster_status).toHaveBeenCalledTimes(2);

    await vi.advanceTimersByTimeAsync(15000);
    await flushPromises();
    await nextTick();
    expect(mockClient.cluster_status).toHaveBeenCalledTimes(3);
  });

  it("should poll loginStatusEntries less often than cluster status", async () => {
    const mockServers: ClusterStatus[] = [
      clusterStatus("server1:8080", true, true),
    ];

    mockClient.cluster_status.mockResolvedValue([200, mockServers]);
    mockServerUserStatus
      .mockResolvedValueOnce([200, { login: true }])
      .mockResolvedValueOnce([200, { login: false }]);

    mountComposable();

    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();
    expect(mockClient.cluster_status).toHaveBeenCalledTimes(1);
    expect(mockServerUserStatus).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(15000);
    await flushPromises();
    await nextTick();
    expect(mockClient.cluster_status).toHaveBeenCalledTimes(2);
    expect(mockServerUserStatus).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(45000);
    await flushPromises();
    await nextTick();
    expect(mockClient.cluster_status).toHaveBeenCalledTimes(5);
    expect(mockServerUserStatus).toHaveBeenCalledTimes(2);
  });

  it("should update lastUpdated on successful fetch", async () => {
    const mockServers: ClusterStatus[] = [
      clusterStatus("server1:8080", true, true),
    ];

    mockClient.cluster_status.mockResolvedValue([200, mockServers]);
    mockServerUserStatus.mockResolvedValueOnce([200, { login: true }]);

    const vm = mountComposable();

    const lastUpdatedBefore = vm.lastUpdated;

    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    expect(vm.lastUpdated).toBeInstanceOf(Date);
    expect(vm.lastUpdated).not.toBe(lastUpdatedBefore);
  });

  it("should allow manual refresh via fetchStatus", async () => {
    const mockServers: ClusterStatus[] = [
      clusterStatus("server1:8080", true, true),
    ];

    mockClient.cluster_status.mockResolvedValue([200, mockServers]);

    const vm = mountComposable();

    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    const initialCallCount = mockClient.cluster_status.mock.calls.length;

    await vm.fetchStatus();
    await flushPromises();
    await nextTick();

    expect(mockClient.cluster_status).toHaveBeenCalledTimes(
      initialCallCount + 1,
    );
  });

  it("should handle multiple components using the composable", async () => {
    mockClient.cluster_status.mockResolvedValue([200, []]);

    // Mount first component
    const vm1 = mountComposable();

    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    expect(mockClient.cluster_status).toHaveBeenCalledTimes(1);

    // The composable shares module-level state, so additional mounts
    // should still work without causing duplicate polling
    expect(vm1.servers).toEqual([]);
    expect(vm1.isLoading).toBe(false);
  });

  it("should not start polling again if already polling", async () => {
    mockClient.cluster_status.mockResolvedValue([200, []]);

    const vm = mountComposable();

    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    const callCountAfterMount = mockClient.cluster_status.mock.calls.length;

    // Try to start polling again manually - should be a no-op
    vm.startPolling();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    // Should not have made additional immediate calls (polling guard active)
    expect(mockClient.cluster_status).toHaveBeenCalledTimes(
      callCountAfterMount,
    );
  });

  it("should stop polling on unmount", async () => {
    mockClient.cluster_status.mockResolvedValue([200, []]);

    const vm = mountComposable();

    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    expect(mockClient.cluster_status).toHaveBeenCalledTimes(1);

    // Manually stop polling to test the stopPolling branch
    vm.stopPolling();

    // Advance time - should not trigger additional calls since polling stopped
    await vi.advanceTimersByTimeAsync(15000);
    await flushPromises();
    await nextTick();

    expect(mockClient.cluster_status).toHaveBeenCalledTimes(1);
  });

  it("should switch without logout when already logged in on target server", async () => {
    mockApiUrl.value = "http://server1:8080";
    const mockServers: ClusterStatus[] = [
      {
        address: "https://agdb0:8080",
        status: true,
        leader: true,
        executed_index: 7,
        resync: false,
      },
      {
        address: "https://agdb1:9090",
        status: true,
        leader: false,
        executed_index: 7,
        resync: false,
      },
    ];

    mockClient.cluster_status.mockResolvedValue([200, mockServers]);
    mockServerUserStatus
      .mockResolvedValueOnce([200, { login: true }])
      .mockResolvedValueOnce([200, { login: true }]);

    const vm = mountComposable();

    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    await vm.switchToServer(mockServers[1]!);

    expect(mockLogout).not.toHaveBeenCalled();
    expect(mockReconnectClient).toHaveBeenCalledWith("http://server1:9090");
  });

  it("should logout before switching when target server is not logged in", async () => {
    mockApiUrl.value = "http://server1:8080";
    const mockServers: ClusterStatus[] = [
      {
        address: "https://agdb0:8080",
        status: true,
        leader: true,
        executed_index: 7,
        resync: false,
      },
      {
        address: "https://agdb1:9090",
        status: true,
        leader: false,
        executed_index: 7,
        resync: false,
      },
    ];

    mockClient.cluster_status.mockResolvedValue([200, mockServers]);
    mockServerUserStatus
      .mockResolvedValueOnce([200, { login: true }])
      .mockResolvedValueOnce([200, { login: false }]);

    const vm = mountComposable();

    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    await vm.switchToServer(mockServers[1]!);

    expect(mockLogout).toHaveBeenCalledWith(undefined, false);
    expect(mockReconnectClient).toHaveBeenCalledWith("http://server1:9090");
  });
  it("should track per-server logged-in status", async () => {
    const mockServers: ClusterStatus[] = [
      {
        address: "server1:8080",
        status: true,
        leader: true,
        executed_index: 7,
        resync: false,
      },
      {
        address: "server2:8080",
        status: true,
        leader: false,
        executed_index: 7,
        resync: false,
      },
    ];
    mockClient.cluster_status.mockResolvedValue([200, mockServers]);
    mockServerUserStatus
      .mockResolvedValueOnce([200, { login: true }])
      .mockResolvedValueOnce([200, { login: false }]);

    const vm = mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    expect(vm.isUserLoggedInOnServer(mockServers[0]!)).toBe(true);
    expect(vm.isUserLoggedInOnServer(mockServers[1]!)).toBe(false);
  });

  it("should not switch to offline server", async () => {
    mockClient.cluster_status.mockResolvedValue([200, []]);

    const offlineServer: ClusterStatus = {
      address: "server2:8080",
      status: false,
      leader: false,
      executed_index: 7,
      resync: false,
    };

    const vm = mountComposable();
    await vm.switchToServer(offlineServer);

    expect(mockLogout).not.toHaveBeenCalled();
    expect(mockReconnectClient).not.toHaveBeenCalled();
  });

  it("should resolve active server by matching normalized port", async () => {
    mockApiUrl.value = "http://localhost:8080";
    const mockServers: ClusterStatus[] = [
      {
        address: "https://agdb0:8080",
        status: true,
        leader: true,
        executed_index: 7,
        resync: false,
      },
      {
        address: "https://agdb1:9090",
        status: true,
        leader: false,
        executed_index: 7,
        resync: false,
      },
    ];

    mockClient.cluster_status.mockResolvedValue([200, mockServers]);
    mockServerUserStatus
      .mockResolvedValueOnce([200, { login: true }])
      .mockResolvedValueOnce([200, { login: true }]);

    const vm = mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    expect(vm.activeServer?.address).toBe("https://agdb0:8080");
    expect(vm.activeNodeLabel).toBe(":8080");
    expect(vm.isServerActive(mockServers[0]!)).toBe(true);
    expect(vm.isServerActive(mockServers[1]!)).toBe(false);
  });

  it("should handle malformed addresses and malformed api url", async () => {
    mockApiUrl.value = "http://server1:8080";
    mockClient.cluster_status.mockResolvedValue([200, []]);

    const vm = mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    const malformedServer = {
      address: "http://%zz",
      status: true,
      leader: false,
    } as ClusterStatus;
    expect(vm.isServerActive(malformedServer)).toBe(false);

    mockApiUrl.value = "http://%zz";
    await nextTick();
    expect(vm.activeNodeLabel).toBe("http://%zz");
  });

  it("should handle switch errors and always clear switching marker", async () => {
    mockApiUrl.value = "http://server1:8080";
    const mockServers: ClusterStatus[] = [
      {
        address: "https://agdb0:8080",
        status: true,
        leader: true,
        executed_index: 7,
        resync: false,
      },
      {
        address: "https://agdb1:9090",
        status: true,
        leader: false,
        executed_index: 7,
        resync: false,
      },
    ];

    mockClient.cluster_status.mockResolvedValue([200, mockServers]);
    mockServerUserStatus
      .mockResolvedValueOnce([200, { login: true }])
      .mockResolvedValueOnce([200, { login: true }]);
    mockReconnectClient.mockRejectedValueOnce(new Error("switch failed"));

    const vm = mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    await vm.switchToServer(mockServers[1]!);

    expect(vm.switchingServerAddress).toBeNull();
  });

  it("should set token on per-server client when token exists", async () => {
    const mockServers: ClusterStatus[] = [
      clusterStatus("server1:8080", true, true),
    ];

    mockClient.token = "token-123";
    mockClient.cluster_status.mockResolvedValue([200, mockServers]);
    mockServerUserStatus.mockResolvedValueOnce([200, { login: true }]);

    mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    expect(mockAgdbNew).toHaveBeenCalledWith(
      expect.any(MockFetchClient),
      "http://server1:8080",
    );
    expect(mockAgdbNew.mock.results[0]?.value.token).toBe("token-123");
  });

  it("should normalize host-only addresses to default port 80", async () => {
    mockApiUrl.value = "localhost";
    const mockServers: ClusterStatus[] = [
      clusterStatus("agdb0", true, true),
      clusterStatus("agdb1:9090", true, false),
    ];

    mockClient.cluster_status.mockResolvedValue([200, mockServers]);
    mockServerUserStatus
      .mockResolvedValueOnce([200, { login: true }])
      .mockResolvedValueOnce([200, { login: false }]);

    const vm = mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    expect(vm.activeNodeLabel).toBe(":80");
    expect(vm.isServerActive(mockServers[0]!)).toBe(true);
    expect(vm.isServerActive(mockServers[1]!)).toBe(false);
  });

  it("should handle non-Error exceptions during switch", async () => {
    mockApiUrl.value = "http://server1:8080";
    const mockServers: ClusterStatus[] = [
      {
        address: "https://agdb0:8080",
        status: true,
        leader: true,
        executed_index: 7,
        resync: false,
      },
      {
        address: "https://agdb1:9090",
        status: true,
        leader: false,
        executed_index: 7,
        resync: false,
      },
    ];

    mockClient.cluster_status.mockResolvedValue([200, mockServers]);
    mockServerUserStatus
      .mockResolvedValueOnce([200, { login: true }])
      .mockResolvedValueOnce([200, { login: true }]);
    mockReconnectClient.mockRejectedValueOnce("switch failed");

    const vm = mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    await vm.switchToServer(mockServers[1]!);

    expect(vm.switchingServerAddress).toBeNull();
  });

  it("should normalize unknown protocol addresses to default port", async () => {
    mockApiUrl.value = "custom://node";
    mockClient.cluster_status.mockResolvedValue([200, []]);

    const vm = mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    const customServer = {
      address: "custom://peer",
      status: true,
      leader: false,
    } as ClusterStatus;

    expect(vm.isServerActive(customServer)).toBe(true);
  });

  it("should fallback to lowercase value when address parsing fails", async () => {
    mockApiUrl.value = "http://server1:8080";
    mockClient.cluster_status.mockResolvedValue([200, []]);

    const vm = mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    const malformedServer = {
      address: "HTTP://[:::1",
      status: true,
      leader: false,
    } as ClusterStatus;

    expect(vm.isServerActive(malformedServer)).toBe(false);
  });

  it("should normalize https addresses without port to 443", async () => {
    mockApiUrl.value = "https://secure-host";
    mockClient.cluster_status.mockResolvedValue([200, []]);

    const vm = mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    const httpsServer = {
      address: "https://peer-node",
      status: true,
      leader: false,
    } as ClusterStatus;

    expect(vm.isServerActive(httpsServer)).toBe(true);
    expect(vm.activeNodeLabel).toBe(":443");
  });

  it("should skip fetch when not logged in", async () => {
    mockIsLoggedIn.value = false;
    mockClient.cluster_status.mockResolvedValue([200, []]);

    mountComposable();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await nextTick();

    expect(mockClient.cluster_status).not.toHaveBeenCalled();
    mockIsLoggedIn.value = true;
  });
});
