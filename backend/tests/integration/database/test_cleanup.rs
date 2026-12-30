//! Tests share one database and run in parallel, so each may only delete its own rows (#156).

use super::common::{self, AccountFactory, UserCleanup};

use std::path::Path;

use diesel::prelude::*;
use master_of_coin_backend::schema::{accounts, users};

#[test]
fn test_user_cleanup_leaves_other_users_alone() {
    let pool = common::get_test_db_pool();
    let mut conn = pool.get().expect("Failed to get connection");

    let bystander = common::create_test_user(&mut conn, "bystander").unwrap();
    let _bystander_cleanup = UserCleanup {
        pool: pool.clone(),
        user_id: bystander.id,
    };
    let bystander_account = AccountFactory::new(bystander.id).build(&mut conn);

    let finished = common::create_test_user(&mut conn, "finished").unwrap();
    let finished_cleanup = UserCleanup {
        pool: pool.clone(),
        user_id: finished.id,
    };
    let finished_account = AccountFactory::new(finished.id).build(&mut conn);

    drop(finished_cleanup);

    let users_left: Vec<uuid::Uuid> = users::table
        .filter(users::id.eq_any([bystander.id, finished.id]))
        .select(users::id)
        .load(&mut conn)
        .unwrap();
    assert_eq!(users_left, [bystander.id]);

    let accounts_left: Vec<uuid::Uuid> = accounts::table
        .filter(accounts::id.eq_any([bystander_account.id, finished_account.id]))
        .select(accounts::id)
        .load(&mut conn)
        .unwrap();
    assert_eq!(accounts_left, [bystander_account.id]);
}

/// Statements in `source` that empty a whole table: `diesel::delete(x::table)` run with no
/// filter. Whitespace is ignored, so rustfmt's line breaks don't matter.
fn whole_table_deletes(source: &str) -> Vec<String> {
    let code: String = source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(str::chars)
        .filter(|c| !c.is_whitespace())
        .collect();

    let mut found = Vec::new();
    for (start, call) in code.match_indices("diesel::delete(") {
        let rest = &code[start + call.len()..];
        let Some((target, after)) = rest.split_once(')') else {
            continue;
        };
        // `delete(x::table.filter(..))` and `delete(x::table.find(..))` name their rows
        // inside the call, so only a bare table reaches the check on what follows it.
        let target = target.trim_end_matches(',');
        if target.ends_with("::table") && !after.starts_with(".filter(") {
            found.push(target.to_string());
        }
    }
    found
}

#[test]
fn test_whole_table_delete_check_tells_scoped_from_unscoped() {
    // Built from parts, or this file would report itself.
    let delete = ["diesel::", "delete("].concat();

    for unscoped in [
        format!("{delete}users::table).execute(conn);"),
        format!("{delete}\n    schema::users::table,\n)\n.execute(conn);"),
    ] {
        assert_eq!(whole_table_deletes(&unscoped).len(), 1, "{unscoped}");
    }
    for scoped in [
        format!("{delete}users::table.find(id)).execute(conn);"),
        format!("{delete}users::table.filter(users::id.eq(id))).execute(conn);"),
        format!("{delete}users::table)\n    .filter(users::id.eq(id))\n    .execute(conn);"),
        format!("// {delete}users::table).execute(conn);"),
    ] {
        assert!(whole_table_deletes(&scoped).is_empty(), "{scoped}");
    }
}

#[test]
fn test_no_test_empties_a_shared_table() {
    fn scan(dir: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let source = std::fs::read_to_string(&path).unwrap();
                for target in whole_table_deletes(&source) {
                    found.push(format!("{}: {target}", path.display()));
                }
            }
        }
    }
    let mut found = Vec::new();
    scan(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests"),
        &mut found,
    );
    assert!(
        found.is_empty(),
        "tests run in parallel on one database; delete only your own rows (UserCleanup): {found:#?}"
    );
}
