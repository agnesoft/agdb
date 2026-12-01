import { computed, ref, watch } from "vue";

export type AgdbNotificationType = "success" | "error" | "info" | "warning";

export type AgdbNotification = {
  type: AgdbNotificationType;
  title?: string;
  message?: string;
  id: string;
  timestamp: number;
  new?: boolean;
  read?: boolean;
};
const notifications = ref<AgdbNotification[]>([]);

const defaultTimeoutToHide = 3000;
/** The history keeps the newest ones only. */
export const MAX_NOTIFICATIONS = 50;
let maxId = 0;

/** When each shown notification hides; errors stay until dismissed. */
const hideTimeouts = new Map<string, number | undefined>();
const hideTimers = new Map<string, ReturnType<typeof setTimeout>>();
/** The user is reading the toasts (pointer or focus on them). */
let hidingPaused = false;

const viewerOpened = ref(false);
const toggleViewerOpened = (): void => {
  viewerOpened.value = !viewerOpened.value;
};
const closeViewer = (): void => {
  viewerOpened.value = false;
};

const markAllAsRead = (notif: AgdbNotification[]): void => {
  notif.forEach((notification) => {
    notification.read = true;
  });
};

watch(viewerOpened, (value) => {
  if (value) {
    markAllAsRead(notifications.value);
  }
});

const hideNotification = (index: string): void => {
  const notification = notifications.value.find((item) => item.id === index);
  if (notification) {
    notification.new = false;
  }
  clearTimeout(hideTimers.get(index));
  hideTimers.delete(index);
  hideTimeouts.delete(index);
};

const scheduleHide = (id: string): void => {
  const timeout = hideTimeouts.get(id);
  if (timeout === undefined || hidingPaused) return;
  clearTimeout(hideTimers.get(id));
  hideTimers.set(
    id,
    setTimeout(() => hideNotification(id), timeout),
  );
};

/** Keeps the shown notifications while the user reads them. */
const pauseHiding = (): void => {
  hidingPaused = true;
  hideTimers.forEach((timer) => clearTimeout(timer));
  hideTimers.clear();
};

/** Hides the shown notifications again, each after its full time. */
const resumeHiding = (): void => {
  // Not paused: the running timers keep their time.
  if (!hidingPaused) return;
  hidingPaused = false;
  hideTimeouts.forEach((_timeout, id) => scheduleHide(id));
};

export type AddNotificationProps = Pick<
  AgdbNotification,
  "message" | "title" | "type"
> & {
  /** Errors stay until dismissed unless given a timeout. */
  timeout?: number;
};

const addNotification = (notification: AddNotificationProps): void => {
  const id = `${maxId++}`;
  const { timeout: given, ...content } = notification;
  const timeout =
    given ?? (notification.type === "error" ? undefined : defaultTimeoutToHide);
  const notificationData = {
    ...content,
    id,
    timestamp: Date.now(),
    new: true,
    read: viewerOpened.value,
  };
  notifications.value.push(notificationData);
  notifications.value
    .splice(0, notifications.value.length - MAX_NOTIFICATIONS)
    .forEach((dropped) => hideNotification(dropped.id));
  hideTimeouts.set(id, timeout);
  scheduleHide(id);
};

const removeNotification = (index: string): void => {
  hideNotification(index);
  notifications.value = notifications.value.filter((item) => item.id !== index);
};

const clearNotifications = (): void => {
  notifications.value.forEach((item) => hideNotification(item.id));
  notifications.value = [];
};

const notificationsReversed = computed(() => {
  return [...notifications.value].reverse();
});

const newNotifications = computed(() => {
  return [...notifications.value.filter((item) => item.new)].reverse();
});

const hasUnreadNotifications = computed(() => {
  return notifications.value.some((item) => !item.read);
});

export const useNotificationStore = () => ({
  notifications,
  addNotification,
  removeNotification,
  hideNotification,
  pauseHiding,
  resumeHiding,
  clearNotifications,
  notificationsReversed,
  newNotifications,
  viewerOpened,
  toggleViewerOpened,
  hasUnreadNotifications,
  closeViewer,
});

export {
  notifications,
  addNotification,
  removeNotification,
  hideNotification,
  pauseHiding,
  resumeHiding,
  clearNotifications,
  notificationsReversed,
  newNotifications,
  viewerOpened,
  toggleViewerOpened,
  hasUnreadNotifications,
  closeViewer,
};
