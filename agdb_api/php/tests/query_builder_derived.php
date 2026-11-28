<?php

// The `DbType` impls that `#[derive(DbType)]` and `#[derive(DbElement)]` make for the types of
// agdb/tests/query_builder_test.rs, which the generated tests pass to the builder.

namespace Agnesoft\AgdbApi;

require_once __DIR__ . "/../src/query_builder.php";

final class TDbType implements DbType
{
    public function db_keys(): array
    {
        return [DbValue::String("value1"), DbValue::String("value2")];
    }

    public function db_element_id(): DbValue|null
    {
        return null;
    }
}

final class EDbType implements DbType
{
    public function db_keys(): array
    {
        return [DbValue::String("value")];
    }

    public function db_element_id(): DbValue|null
    {
        return DbValue::String("E");
    }
}

const T_DbType = new TDbType();

const E_DbType = new EDbType();
