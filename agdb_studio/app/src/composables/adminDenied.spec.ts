import { describe, expect, it, vi } from "vitest";

const { addNotification } = vi.hoisted(() => ({ addNotification: vi.fn() }));
vi.mock("@agdb-studio/notification/src/composables/notificationStore", () => ({
  addNotification,
}));

import { notifyAdminDenied } from "./adminDenied";

describe("notifyAdminDenied", () => {
  it("tells a user who is not an admin", () => {
    notifyAdminDenied("not-admin");
    expect(addNotification).toHaveBeenLastCalledWith(
      expect.objectContaining({ type: "warning", title: "Admins only" }),
    );
  });

  it("tells when the admin rights could not be checked", () => {
    notifyAdminDenied("unchecked");
    expect(addNotification).toHaveBeenLastCalledWith(
      expect.objectContaining({ title: "Could not check admin rights" }),
    );
  });
});
