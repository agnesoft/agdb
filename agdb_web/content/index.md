---
title: agdb
description: Application‑native graph database with constant‑time queries and no query language
seo:
  title: agdb - Application native graph database
  description: Embedded or server graph database with constant-time queries written in your application language instead of a query language. ACID, single file, open source.
---

::home-page
#code

```bash
cargo add agdb
```

```rs
use agdb::{Db, DbId, DbType, QueryBuilder};

#[derive(Debug, DbType)]
struct User { db_id: Option<DbId>, name: String }

let db = Db::new("db_file.agdb")?;
let users = vec![User { db_id: None, name: "Alice".into() }];
db.exec_mut(QueryBuilder::insert().nodes().values(&users).query())?;

let alice: User = db
    .exec(QueryBuilder::select().elements::<User>().search().elements()
        .where_().key("name").value("Alice").query())?
    .try_into()?;
println!("{alice:?}"); // User { db_id: Some(DbId(1)), name: "Alice" }
```

::
