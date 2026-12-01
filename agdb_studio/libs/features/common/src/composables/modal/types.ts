import type { Content } from "../content/types";

export type Modal = {
  header: string;
  content: Content[];
  wide?: boolean;
  /** Confirming destroys or changes data: red confirm, focus starts on Cancel. */
  danger?: boolean;
};

export type Button = {
  className: string;
  text: string;
  action: () => void | Promise<void>;
  type?: "button" | "submit" | "reset";
  /** Stable `data-testid` suffix, for buttons whose text varies. */
  testId?: string;
};
