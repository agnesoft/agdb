"""The `DbType` impls that `#[derive(DbType)]` and `#[derive(DbElement)]` make
for the types of agdb/tests/query_builder_test.rs, which the generated tests
pass to the builder."""

from __future__ import annotations

from agdb_api import DbType, DbValue

__all__ = ["E_DbType", "T_DbType"]


class TDbType(DbType):
    def db_keys(self) -> list[DbValue]:
        return [DbValue.String("value1"), DbValue.String("value2")]

    def db_element_id(self) -> DbValue | None:
        return None


class EDbType(DbType):
    def db_keys(self) -> list[DbValue]:
        return [DbValue.String("value")]

    def db_element_id(self) -> DbValue | None:
        return DbValue.String("E")


T_DbType = TDbType()

E_DbType = EDbType()
