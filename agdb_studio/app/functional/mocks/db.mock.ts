import { MOCK_USER_STATUS } from "./auth.mock";
import type { ServerDatabase } from "@agnesoft/agdb_api" with {
  "resolution-mode": "import",
};

export const MOCK_DATABASE_LIST: ServerDatabase[] = [
  {
    db: "users",
    owner: "admin",
    db_type: "memory",
    role: "admin",
    size: 2568,
    backup: 0,
    created: 0,
  },
  {
    db: "orders",
    owner: "admin",
    db_type: "memory",
    role: "admin",
    size: 2568,
    backup: 1754213481,
    created: 0,
  },
  {
    db: "products",
    owner: "admin",
    db_type: "memory",
    role: "admin",
    size: 2568,
    backup: 0,
    created: 0,
  },
];

/** The same databases owned by the logged-in user: every action is offered. */
export const MOCK_OWN_DATABASE_LIST: ServerDatabase[] = MOCK_DATABASE_LIST.map(
  (db) => ({ ...db, owner: MOCK_USER_STATUS.username }),
);
