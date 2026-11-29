import { vi, describe, it, beforeEach, afterEach, expect } from "vitest";
import UserTable from "./UserTable.vue";
import { mount, shallowMount } from "@vue/test-utils";
import { ref, nextTick } from "vue";
import type { UserStatus } from "@agnesoft/agdb_api";

const users = ref<UserStatus[]>([
  {
    username: "admin_user",
    admin: true,
    login: false,
    sessions: [],
  },
  {
    username: "test_user",
    admin: false,
    login: false,
    sessions: [],
  },
]);

vi.mock("../composables/userStore", () => {
  return {
    useUserStore: () => {
      return { users };
    },
  };
});

const objectUrls = {
  createObjectURL: URL.createObjectURL,
  revokeObjectURL: URL.revokeObjectURL,
};

describe("UserTable", () => {
  afterEach(() => {
    // jsdom has no object URLs: the stubs go after each test.
    Object.assign(URL, objectUrls);
    vi.restoreAllMocks();
  });
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("renders", () => {
    const wrapper = shallowMount(UserTable);
    expect(wrapper.exists()).toBe(true);
  });
  it("should render message when no users", () => {
    users.value = [];
    const wrapper = mount(UserTable);
    // wait for Vue to flush reactivity
    return nextTick().then(() => {
      expect(wrapper.text()).toContain("No users found");
    });
  });

  it("renders admin user first with crown next to username", async () => {
    users.value = [
      {
        username: "admin_user",
        admin: true,
        login: true,
        sessions: [
          { agent: "browser", created: 1000, expires_at: 2000, session: "s1" },
        ],
      },
      {
        username: "test_user",
        admin: false,
        login: false,
        sessions: [],
      },
    ];

    const wrapper = mount(UserTable);
    await nextTick();

    const usernameCells = wrapper.findAll(
      '[data-testid="table-cell-username"]',
    );
    expect(usernameCells).toHaveLength(2);

    expect(usernameCells[0]?.text()).toContain("admin_user");
    expect(usernameCells[0]?.find(".crown-icon").exists()).toBe(true);

    expect(usernameCells[1]?.text()).toContain("test_user");
    expect(usernameCells[1]?.find(".crown-icon").exists()).toBe(false);
  });

  it("exports the users with whether each is an admin", async () => {
    users.value = [
      { username: "admin_user", admin: true, login: false, sessions: [] },
    ];
    URL.createObjectURL = vi.fn(() => "blob:test");
    URL.revokeObjectURL = vi.fn();
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(
      () => undefined,
    );
    const wrapper = mount(UserTable);
    await nextTick();

    await wrapper.find('[data-testid="table-export-menu"]').trigger("click");
    await wrapper.find('[data-testid="table-export-json"]').trigger("click");

    const blob = vi.mocked(URL.createObjectURL).mock.calls[0]?.[0] as Blob;
    expect(JSON.parse(await blob.text())).toEqual([
      { username: "admin_user", admin: true, sessionCount: 0 },
    ]);
  });
});
