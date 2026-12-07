import { describe, it, expect, vi, beforeEach } from "vitest";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import LoginForm from "./LoginForm.vue";
import { AgdbApiError } from "@agnesoft/agdb_api";
import {
  markSessionExpired,
  rememberRedirect,
} from "@agdb-studio/router/src/loginRedirect";

const { loginMock, logoutMock, pushMock, currentRoute } = vi.hoisted(() => {
  return {
    loginMock: vi.fn(),
    logoutMock: vi.fn(),
    pushMock: vi.fn(),
    currentRoute: {
      value: {
        query: {} as { server?: string },
      },
    },
  };
});

vi.mock("@agdb-studio/auth/src/auth", () => {
  return {
    useAuth: () => ({
      login: loginMock,
      logout: logoutMock,
    }),
  };
});
vi.mock("@agdb-studio/router/src/router", () => {
  return {
    getRouter: () => ({
      currentRoute: currentRoute,
      push: pushMock,
    }),
  };
});

const byId = (wrapper: VueWrapper, id: string) =>
  wrapper.find(`[data-testid="${id}"]`);

const fill = async (wrapper: VueWrapper, cluster = false) => {
  await byId(wrapper, "inputUsername").setValue("test");
  await byId(wrapper, "inputPassword").setValue("test");
  await byId(wrapper, "inputServer").setValue("https://localhost:3000");
  await wrapper.find("#cluster-login").setValue(cluster);
};

const submit = async (wrapper: VueWrapper) => {
  await wrapper.find(".login-form form").trigger("submit");
  await flushPromises();
};

describe("LoginForm", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    sessionStorage.clear();
    currentRoute.value.query = {};
  });

  it("focuses username input by default", async () => {
    const wrapper = mount(LoginForm, { attachTo: document.body });

    const usernameInput = byId(wrapper, "inputUsername");
    expect(document.activeElement).toBe(usernameInput.element);

    wrapper.unmount();
  });

  it("gives password managers the right hints", () => {
    const wrapper = mount(LoginForm);
    expect(byId(wrapper, "inputServer").attributes("autocomplete")).toBe("url");
    // Text, so addresses without a scheme are accepted.
    expect(byId(wrapper, "inputServer").attributes("type")).toBe("text");
    expect(byId(wrapper, "inputUsername").attributes("autocomplete")).toBe(
      "username",
    );
    expect(byId(wrapper, "inputPassword").attributes("autocomplete")).toBe(
      "current-password",
    );
  });

  it("logs in and returns to the remembered page", async () => {
    loginMock.mockResolvedValue("token");
    rememberRedirect("/query/alice/main");

    const wrapper = mount(LoginForm);
    await fill(wrapper);
    await submit(wrapper);

    expect(loginMock).toHaveBeenCalledWith({
      username: "test",
      password: "test",
      server: "https://localhost:3000",
      cluster: false,
    });
    expect(pushMock).toHaveBeenCalledWith("/query/alice/main");
  });

  it("logs in on all cluster nodes and goes home without a remembered page", async () => {
    loginMock.mockResolvedValue("token");

    const wrapper = mount(LoginForm);
    await fill(wrapper, true);
    await submit(wrapper);

    expect(loginMock).toHaveBeenCalledWith(
      expect.objectContaining({ cluster: true }),
    );
    expect(pushMock).toHaveBeenCalledWith({ name: "home" });
  });

  it("uses the server from the route", () => {
    currentRoute.value.query = { server: "http://other:3000" };
    const wrapper = mount(LoginForm);
    expect(
      (byId(wrapper, "inputServer").element as HTMLInputElement).value,
    ).toBe("http://other:3000");
  });

  it("disables the button while logging in, so it can't be sent twice", async () => {
    let resolve!: (token: string) => void;
    loginMock.mockReturnValue(new Promise((r) => (resolve = r)));

    const wrapper = mount(LoginForm);
    await fill(wrapper);
    await wrapper.find(".login-form form").trigger("submit");
    await wrapper.find(".login-form form").trigger("submit");

    expect(loginMock).toHaveBeenCalledOnce();
    expect(byId(wrapper, "buttonLogin").attributes("disabled")).toBeDefined();
    expect(wrapper.find("form").attributes("aria-busy")).toBe("true");
    resolve("token");
    await flushPromises();
  });

  it("says invalid credentials on a 401 and clears the password", async () => {
    loginMock.mockRejectedValue(AgdbApiError.with_status(401, "Unauthorized"));

    const wrapper = mount(LoginForm);
    await fill(wrapper);
    await submit(wrapper);

    const error = byId(wrapper, "errorMessage");
    expect(error.attributes("role")).toBe("alert");
    expect(error.text()).toBe("Invalid username or password.");
    expect(
      (byId(wrapper, "inputPassword").element as HTMLInputElement).value,
    ).toBe("");
    expect(byId(wrapper, "inputUsername").attributes("aria-describedby")).toBe(
      "login-error",
    );
    expect(pushMock).not.toHaveBeenCalled();
  });

  it("shows other server errors with their status", async () => {
    loginMock.mockRejectedValueOnce(
      AgdbApiError.with_status(503, "Unavailable"),
    );
    const wrapper = mount(LoginForm);
    await fill(wrapper);
    await submit(wrapper);
    expect(byId(wrapper, "errorMessage").text()).toBe(
      "The server could not log you in (503): Unavailable",
    );

    loginMock.mockRejectedValueOnce(AgdbApiError.with_status(500, ""));
    await submit(wrapper);
    expect(byId(wrapper, "errorMessage").text()).toBe(
      "The server could not log you in (500).",
    );
  });

  it("says the server can't be reached when there is no response or client", async () => {
    loginMock.mockRejectedValueOnce(new TypeError("Failed to fetch"));
    const wrapper = mount(LoginForm);
    await fill(wrapper);
    await submit(wrapper);
    expect(byId(wrapper, "errorMessage").text()).toContain(
      "Can't reach the server at https://localhost:3000",
    );

    loginMock.mockRejectedValueOnce(
      AgdbApiError.new("connect", "fetch failed"),
    );
    await submit(wrapper);
    expect(byId(wrapper, "errorMessage").text()).toContain(
      "Can't reach the server at https://localhost:3000",
    );

    // No client: login resolves without a token.
    loginMock.mockResolvedValueOnce(undefined);
    await byId(wrapper, "inputServer").setValue("");
    await submit(wrapper);
    expect(byId(wrapper, "errorMessage").text()).toMatch(
      /^Can't reach the server\. /,
    );
    expect(pushMock).not.toHaveBeenCalled();
  });

  it("shows and hides the password", async () => {
    const wrapper = mount(LoginForm);
    const toggle = byId(wrapper, "togglePassword");
    expect(toggle.attributes("aria-label")).toBe("Show password");
    await toggle.trigger("click");
    expect(byId(wrapper, "inputPassword").attributes("type")).toBe("text");
    expect(toggle.attributes("aria-pressed")).toBe("true");
    expect(toggle.attributes("aria-label")).toBe("Hide password");
    await toggle.trigger("click");
    expect(byId(wrapper, "inputPassword").attributes("type")).toBe("password");
  });

  it("explains an expired session once, until the next attempt", async () => {
    markSessionExpired();
    loginMock.mockRejectedValue(AgdbApiError.with_status(401, "Unauthorized"));
    const wrapper = mount(LoginForm);
    expect(byId(wrapper, "sessionExpired").attributes("role")).toBe("status");

    await fill(wrapper);
    await submit(wrapper);
    expect(byId(wrapper, "sessionExpired").exists()).toBe(false);

    // Not shown again on the next visit.
    expect(byId(mount(LoginForm), "sessionExpired").exists()).toBe(false);
  });
});
