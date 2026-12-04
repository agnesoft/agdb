import type { ServerDatabase } from "@agnesoft/agdb_api";
import {
  dateFormatter,
  numberFormatter,
} from "@agdb-studio/common/src/composables/table/utils";
import { convertArrayOfStringsToContent } from "@agdb-studio/common/src/composables/content/utils";
import { useContentInputs } from "@agdb-studio/common/src/composables/content/inputs";
import { KEY_MODAL } from "@agdb-studio/common/src/composables/modal/constants";
import useModal from "@agdb-studio/common/src/composables/modal/modal";
import { addNotification } from "@agdb-studio/notification/src/composables/notificationStore";
import { useDbStore } from "./dbStore";
import {
  dbAudit,
  dbBackup,
  dbClear,
  dbConvert,
  dbCopy,
  dbDelete,
  dbOptimize,
  dbRemove,
  dbRename,
  dbRollback,
  dbRestore,
} from "./dbActions";
import { useAdmin } from "@agdb-studio/router/src/admin";
import { useAccount } from "@agdb-studio/auth/src/account";
import type {
  Column,
  TCellType,
  TRow,
} from "@agdb-studio/common/src/composables/table/types";
import type {
  Action,
  ActionFn,
  ActionProps,
  Content,
} from "@agdb-studio/common/src/composables/content/types";

const { getInputValue } = useContentInputs();
const { openModal } = useModal();
const { getDbName } = useDbStore();
const { isAdminView } = useAdmin();
const { username } = useAccount();

export type DbActionProps = ActionProps<ServerDatabase>;

/*
 * Who may run an action, as the server checks it. The server admin manages
 * every database in the admin view.
 */
const dbAdminOnly = (db: ServerDatabase): boolean =>
  isAdminView.value || db.role === "admin";
const canWrite = (db: ServerDatabase): boolean =>
  isAdminView.value || db.role !== "read";
const ownerOnly = (db: ServerDatabase): boolean =>
  isAdminView.value || db.owner === username.value;

/** Who may run each action; any role may audit and copy. */
const AVAILABLE: Partial<Record<string, (db: ServerDatabase) => boolean>> = {
  backup: dbAdminOnly,
  clear: dbAdminOnly,
  convert: dbAdminOnly,
  delete: ownerOnly,
  optimize: canWrite,
  remove: ownerOnly,
  rename: ownerOnly,
  restore: dbAdminOnly,
  rollback: dbAdminOnly,
};

const getConfirmationHeaderFn: ActionFn<ServerDatabase, string> = ({
  params,
}: DbActionProps) => `Confirm action for ${params.owner}/${params.db}`;

const allDbActions: Action<ServerDatabase>[] = [
  {
    key: "audit",
    label: "Audit",
    action: ({ params }: DbActionProps) =>
      dbAudit(params).then((res) => {
        const content: Content[] = res[1].length
          ? [
              {
                table: {
                  headers: ["Timestamp", "User", "Query"],
                  rows: res[1].map((item) => [
                    dateFormatter(item.timestamp),
                    item.username,
                    JSON.stringify(item.query),
                  ]),
                  columnClasses: [undefined, undefined, "cell-break-all"],
                },
              },
            ]
          : convertArrayOfStringsToContent(["No audit logs found."]);

        openModal({
          header: `Audit log of ${params.owner}/${params.db}`,
          content,
          wide: true,
        });
      }),
  },
  {
    key: "backup",
    label: "Backup",
    action: ({ params }: DbActionProps) =>
      dbBackup(params).then(() => {
        addNotification({
          type: "success",
          title: "Backup created",
          message: `Backup of ${getDbName(params)} has been created successfully.`,
        });
      }),
    confirmation: [
      ...convertArrayOfStringsToContent(
        ["Are you sure you want to backup this database?"],
        { emphasizedWords: ["backup"] },
      ),
      ...convertArrayOfStringsToContent([
        "This will replace the existing backup with a copy of the current db.",
      ]),
    ],
    confirmationHeader: getConfirmationHeaderFn,
    danger: true,
    confirmText: "Back up",
  },
  {
    key: "clear",
    label: "Clear",
    actions: [
      {
        key: "all",
        label: "All",
        action: ({ params }: DbActionProps) =>
          dbClear({ ...params, resource: "all" }).then(() => {
            addNotification({
              type: "success",
              title: "Database cleared",
              message: `Database ${getDbName(
                params,
              )} has been cleared successfully.`,
            });
          }),
        confirmation: convertArrayOfStringsToContent(
          [
            "Are you sure you want to clear all resources of this database?",
            "This will reset the database.",
          ],
          { emphasizedWords: ["clear", "all"] },
        ),
        confirmationHeader: getConfirmationHeaderFn,
        danger: true,
        confirmText: "Clear all",
      },
      {
        key: "db",
        label: "Db only",
        action: ({ params }: DbActionProps) =>
          dbClear({ ...params, resource: "db" }).then(() => {
            addNotification({
              type: "success",
              title: "Database cleared",
              message: `The data of ${getDbName(
                params,
              )} has been cleared successfully.`,
            });
          }),
        confirmation: convertArrayOfStringsToContent(
          [
            "Are you sure you want to clear this database?",
            "This will remove all data.",
          ],
          { emphasizedWords: ["clear", "database"] },
        ),
        confirmationHeader: getConfirmationHeaderFn,
        danger: true,
        confirmText: "Clear database",
      },
      {
        key: "audit",
        label: "Audit only",
        action: ({ params }: DbActionProps) =>
          dbClear({ ...params, resource: "audit" }).then(() => {
            addNotification({
              type: "success",
              title: "Audit log cleared",
              message: `Audit log of ${getDbName(
                params,
              )} has been cleared successfully.`,
            });
          }),
        confirmation: convertArrayOfStringsToContent(
          ["Are you sure you want to clear the audit log of this database?"],
          { emphasizedWords: ["clear", "audit"] },
        ),
        confirmationHeader: getConfirmationHeaderFn,
        danger: true,
        confirmText: "Clear audit",
      },
      {
        key: "backup",
        label: "Backup only",
        action: ({ params }: DbActionProps) =>
          dbClear({ ...params, resource: "backup" }).then(() => {
            addNotification({
              type: "success",
              title: "Backup cleared",
              message: `Backup of ${getDbName(
                params,
              )} has been cleared successfully.`,
            });
          }),
        confirmation: convertArrayOfStringsToContent(
          ["Are you sure you want to clear the backup of this database?"],
          { emphasizedWords: ["clear", "backup"] },
        ),
        confirmationHeader: getConfirmationHeaderFn,
        danger: true,
        confirmText: "Clear backup",
      },
    ],
  },
  {
    key: "convert",
    label: "Convert",
    actions: [
      {
        key: "memory",
        label: "Memory",
        action: ({ params }: DbActionProps) =>
          dbConvert({ ...params, db_type: "memory" }).then(() => {
            addNotification({
              type: "success",
              title: "Database converted",
              message: `Database ${getDbName(params)} has been converted to memory only successfully.`,
            });
          }),
        confirmation: convertArrayOfStringsToContent(
          ["Are you sure you want to convert this database to memory only?"],
          { emphasizedWords: ["convert", "memory"] },
        ),
        confirmationHeader: getConfirmationHeaderFn,
        confirmText: "Convert",
      },
      {
        key: "file",
        label: "File",
        action: ({ params }: DbActionProps) =>
          dbConvert({ ...params, db_type: "file" }).then(() => {
            addNotification({
              type: "success",
              title: "Database converted",
              message: `Database ${getDbName(params)} has been converted to file based successfully.`,
            });
          }),
        confirmation: convertArrayOfStringsToContent(
          [
            "Are you sure you want to convert this database to file based database?",
          ],
          { emphasizedWords: ["convert", "file"] },
        ),
        confirmationHeader: getConfirmationHeaderFn,
        confirmText: "Convert",
      },
      {
        key: "mapped",
        label: "Mapped",
        action: ({ params }: DbActionProps) =>
          dbConvert({ ...params, db_type: "mapped" }).then(() => {
            addNotification({
              type: "success",
              title: "Database converted",
              message: `Database ${getDbName(params)} has been converted to memory mapped successfully.`,
            });
          }),
        confirmation: convertArrayOfStringsToContent(
          [
            "Are you sure you want to convert this database to memory mapped database?",
          ],
          { emphasizedWords: ["convert", "mapped"] },
        ),
        confirmationHeader: getConfirmationHeaderFn,
        confirmText: "Convert",
      },
    ],
  },
  {
    key: "copy",
    label: "Copy",
    action: async ({ params }: DbActionProps) => {
      const new_db = getInputValue<string>(KEY_MODAL, "new_db")?.toString();
      const new_owner = getInputValue<string>(
        KEY_MODAL,
        "new_owner",
      )?.toString();
      const { db, owner } = params;
      return dbCopy({ db, owner, new_db, new_owner }).then(() => {
        addNotification({
          type: "success",
          title: "Database copied",
          message: `Database ${getDbName(
            params,
          )} has been copied successfully.`,
        });
      });
    },
    confirmation: ({ params }: DbActionProps) => {
      const new_name: Content = {
        input: {
          key: "new_db",
          label: "Name",
          type: "text",
          autofocus: true,
          required: true,
        },
      };

      if (isAdminView.value) {
        const new_owner: Content = {
          input: {
            key: "new_owner",
            label: "Owner",
            type: "text",
            required: true,
            value: params.owner,
          },
        };
        return [
          ...convertArrayOfStringsToContent([
            "Insert name and owner of the new database.",
          ]),
          new_name,
          new_owner,
        ];
      }
      return [
        ...convertArrayOfStringsToContent(["Insert name of the new database."]),
        new_name,
      ];
    },
    confirmationHeader: getConfirmationHeaderFn,
    confirmText: "Copy",
  },
  {
    key: "delete",
    label: "Delete",
    action: ({ params }: DbActionProps) =>
      dbDelete(params).then(() => {
        addNotification({
          type: "success",
          title: "Database deleted",
          message: `Database ${getDbName(params)} has been deleted successfully.`,
        });
      }),
    // Typing the name makes deleting the wrong database unlikely.
    confirmation: ({ params }: DbActionProps) => [
      ...convertArrayOfStringsToContent(
        ["Are you sure you want to delete this database?"],
        { emphasizedWords: ["delete"] },
      ),
      ...convertArrayOfStringsToContent(
        ["This will permanently delete all data."],
        { emphasizedWords: ["all data"] },
      ),
      {
        input: {
          key: "confirm_db",
          label: `Type ${params.db} to confirm`,
          type: "text",
          autofocus: true,
          required: true,
          autocomplete: "off",
          rules: [
            (value: string) =>
              value === params.db ? undefined : "The name does not match.",
          ],
        },
      },
    ],
    confirmationHeader: getConfirmationHeaderFn,
    danger: true,
    confirmText: "Delete database",
  },
  {
    key: "optimize",
    label: "Optimize",
    action: ({ params }: DbActionProps) =>
      dbOptimize(params).then(() => {
        addNotification({
          type: "success",
          title: "Database optimized",
          message: `Database ${getDbName(params)} has been optimized successfully.`,
        });
      }),
    confirmation: convertArrayOfStringsToContent(
      ["Are you sure you want to optimize this database?"],
      { emphasizedWords: ["optimize"] },
    ),
    confirmationHeader: getConfirmationHeaderFn,
    confirmText: "Optimize",
  },

  {
    key: "remove",
    label: "Remove",
    action: ({ params }: DbActionProps) =>
      dbRemove(params).then(() => {
        addNotification({
          type: "success",
          title: "Database removed",
          message: `Database ${getDbName(params)} has been removed successfully.`,
        });
      }),
    confirmation: convertArrayOfStringsToContent(
      [
        "Are you sure you want to remove this database?",
        "This will only disassociate the database from the server. No data will be deleted.",
      ],
      { emphasizedWords: ["remove"] },
    ),
    confirmationHeader: getConfirmationHeaderFn,
    danger: true,
    confirmText: "Remove database",
  },
  {
    key: "rename",
    label: "Rename",
    action: async ({ params }: DbActionProps) => {
      const new_db = getInputValue<string>(KEY_MODAL, "new_db")?.toString();
      const new_owner = getInputValue<string>(
        KEY_MODAL,
        "new_owner",
      )?.toString();
      const { db, owner } = params;
      return dbRename({ db, owner, new_db, new_owner }).then(() => {
        addNotification({
          type: "success",
          title: "Database renamed",
          message: `Database ${getDbName(
            params,
          )} has been renamed successfully.`,
        });
      });
    },

    confirmation: ({ params }: DbActionProps) => {
      const new_name: Content = {
        input: {
          key: "new_db",
          label: "Name",
          type: "text",
          autofocus: true,
          required: true,
          value: params.db,
        },
      };

      if (isAdminView.value) {
        const new_owner: Content = {
          input: {
            key: "new_owner",
            label: "Owner",
            type: "text",
            required: true,
            value: params.owner,
          },
        };
        return [
          ...convertArrayOfStringsToContent([
            "Insert new name and new owner of the database.",
          ]),
          new_name,
          new_owner,
        ];
      }
      return [
        ...convertArrayOfStringsToContent(["Insert name of the new database."]),
        new_name,
      ];
    },
    confirmationHeader: getConfirmationHeaderFn,
    confirmText: "Rename",
  },
  {
    key: "restore",
    label: "Restore",
    action: ({ params }: DbActionProps) =>
      dbRestore(params).then(() => {
        addNotification({
          type: "success",
          title: "Database restored",
          message: `Backup of ${getDbName(params)} has been restored successfully.`,
        });
      }),
    confirmation: convertArrayOfStringsToContent(
      [
        "Are you sure you want to restore backup of this database?",
        "This will replace the existing db with the backup while keeping the backup.",
      ],
      { emphasizedWords: ["restore"] },
    ),
    confirmationHeader: getConfirmationHeaderFn,
    danger: true,
    confirmText: "Restore backup",
  },
  {
    key: "rollback",
    label: "Rollback",
    action: ({ params }: DbActionProps) =>
      dbRollback(params).then(() => {
        addNotification({
          type: "success",
          title: "Database rolled back",
          message: `Database ${getDbName(params)} has been rolled back successfully.`,
        });
      }),
    confirmation: convertArrayOfStringsToContent(
      [
        "Are you sure you want to rollback this database?",
        "This will swap the existing db with the backup.",
      ],
      { emphasizedWords: ["rollback"] },
    ),
    confirmationHeader: getConfirmationHeaderFn,
    danger: true,
    confirmText: "Roll back",
  },
];

const dbActions: Action<ServerDatabase>[] = allDbActions.map((action) => ({
  ...action,
  available: AVAILABLE[action.key],
}));

/** A time in seconds as ISO text in exported files; none for no time. */
const timestampExport = (value: TCellType): string =>
  typeof value === "number" && value
    ? new Date(value * 1000).toISOString()
    : "";

const dbColumns: Column<TRow>[] = [
  { key: "role", title: "Role", sortable: true },
  { key: "owner", title: "Owner", sortable: true },
  { key: "db", title: "Name", sortable: true },
  { key: "db_type", title: "Type", sortable: true },
  {
    key: "size",
    title: "Size",
    valueFormatter: numberFormatter,
    sortable: true,
  },
  {
    key: "backup",
    title: "Backup",
    sortable: true,
    valueFormatter: dateFormatter,
    exportFormatter: timestampExport,
  },
  {
    key: "actions",
    title: "Actions",
    actions: dbActions as unknown as Action<TRow>[],
    actionsLabel: (row: TRow) => `Actions for ${row.owner}/${row.db}`,
  },
];

export { dbActions, dbColumns, getConfirmationHeaderFn, timestampExport };
