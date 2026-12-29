//! Owner: agent S1. Database handle, migrations, and shared helpers.

use rasidu_api::{ApiError, ApiResult, Ctx, Milli, OrgSettings, RoleKind};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::path::Path;
use std::sync::Mutex;

const SCHEMA_V1: &str = include_str!("schema.sql");
const SCHEMA_V2: &str = include_str!("schema_v2.sql");
const SCHEMA_V3: &str = include_str!("schema_v3.sql");
const SCHEMA_V4: &str = include_str!("schema_v4.sql");
const SCHEMA_V5: &str = include_str!("schema_v5.sql");
const SCHEMA_V6: &str = include_str!("schema_v6.sql");
/// Current schema version (`PRAGMA user_version`).
pub const SCHEMA_VERSION: i64 = 6;
/// Tables without change_log triggers.
const NO_SYNC_TABLES: &[&str] = &["change_log", "idempotency_key"];
/// Prefix of the search index tables (FTS5 and its shadow tables). They are local only.
const SEARCH_TABLE_PREFIX: &str = "product_fts";

fn is_synced_table(name: &str) -> bool {
    !NO_SYNC_TABLES.contains(&name) && !name.starts_with(SEARCH_TABLE_PREFIX)
}
/// Columns that never go to the change_log.
const SECRET_COLUMNS: &[&str] = &["password_hash", "pin_hash"];

pub struct Db {
    conn: Mutex<Connection>,
    /// True for a database file: a different connection or process can write to it.
    is_shared: bool,
    /// True for a handle that never migrates. Each transaction then checks the schema version again.
    is_guest: bool,
}

pub fn internal<E: std::fmt::Display>(e: E) -> ApiError {
    ApiError::Internal(e.to_string())
}

impl Db {
    pub fn open(path: &Path) -> ApiResult<Self> {
        Self::init(Connection::open(path).map_err(internal)?, true)
    }

    pub fn open_in_memory() -> ApiResult<Self> {
        Self::init(Connection::open_in_memory().map_err(internal)?, false)
    }

    fn init(mut conn: Connection, is_shared: bool) -> ApiResult<Self> {
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;")
            .map_err(internal)?;
        migrate(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            is_shared,
            is_guest: false,
        })
    }

    /// Opens an existing database for a second program (the MCP server). It never makes a file, never
    /// migrates and never changes the journal mode. A different schema version gives `Conflict`.
    /// `write` = false gives a connection that SQLite itself keeps read-only.
    pub fn open_guest(path: &Path, write: bool) -> ApiResult<Self> {
        if !path.is_file() {
            return Err(ApiError::NotFound("the Rasidu database".into()));
        }
        let mode = if write {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        let conn = Connection::open_with_flags(path, mode | OpenFlags::SQLITE_OPEN_NO_MUTEX)
            .map_err(internal)?;
        conn.busy_timeout(std::time::Duration::from_secs(3))
            .map_err(internal)?;
        conn.execute_batch(if write {
            "PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;"
        } else {
            "PRAGMA query_only=ON;"
        })
        .map_err(internal)?;
        check_version(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            is_shared: true,
            is_guest: true,
        })
    }

    /// Gives a function that stops the current query from a different thread.
    pub fn interrupter(&self) -> ApiResult<impl Fn() + Send + 'static> {
        let handle = self.conn.lock().map_err(internal)?.get_interrupt_handle();
        Ok(move || handle.interrupt())
    }

    /// Runs `f` with the connection.
    pub fn with_conn<T>(&self, f: impl FnOnce(&mut Connection) -> ApiResult<T>) -> ApiResult<T> {
        let mut guard = self.conn.lock().map_err(internal)?;
        if self.is_shared {
            refresh_search_cache(&guard)?;
        }
        f(&mut guard)
    }

    /// Runs `f` in one transaction. Commits on `Ok`, rolls back on `Err`.
    pub fn with_tx<T>(
        &self,
        f: impl FnOnce(&rusqlite::Transaction) -> ApiResult<T>,
    ) -> ApiResult<T> {
        let mut guard = self.conn.lock().map_err(internal)?;
        let tx = guard
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(internal)?;
        if self.is_guest {
            check_version(&tx)?;
        }
        let out = f(&tx)?;
        tx.commit().map_err(internal)?;
        Ok(out)
    }
}

/// `Conflict` when the database does not have the schema version of this program.
fn check_version(conn: &Connection) -> ApiResult<()> {
    let found: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(internal)?;
    if found == SCHEMA_VERSION {
        return Ok(());
    }
    Err(ApiError::Conflict(format!(
        "The database has version {found}, but this program needs version {SCHEMA_VERSION}."
    )))
}

/// Reads the search index once so that FTS5 loads its current structure.
/// Reason: FTS5 keeps a structure cache for each connection. After a write from a different connection,
/// `PRAGMA quick_check` on a connection with an old cache reports "malformed inverted index", although the
/// data is correct (SQLite 3.46). A read of the index refreshes the cache. The read uses the index only.
fn refresh_search_cache(conn: &Connection) -> ApiResult<()> {
    let mut st = conn
        .prepare_cached("SELECT rowid FROM product_fts WHERE product_fts MATCH '\"zzqxj\"' LIMIT 1")
        .map_err(internal)?;
    let mut rows = st.query([]).map_err(internal)?;
    rows.next().map_err(internal)?;
    Ok(())
}

/// Applies the versioned migrations. Each version runs in one transaction.
fn migrate(conn: &mut Connection) -> ApiResult<()> {
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(internal)?;
    if version >= SCHEMA_VERSION {
        return Ok(());
    }
    let tx = conn.transaction().map_err(internal)?;
    if version < 1 {
        tx.execute_batch(SCHEMA_V1).map_err(internal)?;
    }
    if version < 2 {
        tx.execute_batch(SCHEMA_V2).map_err(internal)?;
    }
    if version < 3 {
        tx.execute_batch(SCHEMA_V3).map_err(internal)?;
    }
    if version < 4 {
        tx.execute_batch(SCHEMA_V4).map_err(internal)?;
    }
    if version < 5 {
        tx.execute_batch(SCHEMA_V5).map_err(internal)?;
    }
    if version < 6 {
        tx.execute_batch(SCHEMA_V6).map_err(internal)?;
    }
    // Add later versions here, in order: `if version < 7 { ... }`. Keep the entries above.
    create_change_log_triggers(&tx)?;
    tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))
        .map_err(internal)?;
    tx.commit().map_err(internal)
}

/// Makes the change_log triggers again for all business tables.
/// The column list comes from `pragma_table_info`, so no table or column is missed.
fn create_change_log_triggers(conn: &Connection) -> ApiResult<()> {
    let tables: Vec<String> = {
        let mut st = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .map_err(internal)?;
        let rows = st
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(internal)?;
        rows.collect::<Result<_, _>>().map_err(internal)?
    };
    for table in tables.iter().filter(|t| is_synced_table(t)) {
        let cols: Vec<String> = {
            let mut st = conn
                .prepare("SELECT name FROM pragma_table_info(?1)")
                .map_err(internal)?;
            let rows = st
                .query_map([table], |r| r.get::<_, String>(0))
                .map_err(internal)?;
            rows.collect::<Result<_, _>>().map_err(internal)?
        };
        let pairs: Vec<String> = cols
            .iter()
            .filter(|c| !SECRET_COLUMNS.contains(&c.as_str()))
            .map(|c| format!("'{c}', NEW.\"{c}\""))
            .collect();
        let payload = format!("json_object({})", pairs.join(", "));
        let at = "strftime('%Y-%m-%dT%H:%M:%fZ','now')";
        let sql = format!(
            "DROP TRIGGER IF EXISTS \"cl_{t}_ai\"; DROP TRIGGER IF EXISTS \"cl_{t}_au\"; DROP TRIGGER IF EXISTS \"cl_{t}_ad\";
             CREATE TRIGGER \"cl_{t}_ai\" AFTER INSERT ON \"{t}\" BEGIN
               INSERT INTO change_log(entity,row_id,op,payload,at) VALUES('{t}', NEW.id, 'upsert', {payload}, {at}); END;
             CREATE TRIGGER \"cl_{t}_au\" AFTER UPDATE ON \"{t}\" BEGIN
               INSERT INTO change_log(entity,row_id,op,payload,at) VALUES('{t}', NEW.id, 'upsert', {payload}, {at}); END;
             CREATE TRIGGER \"cl_{t}_ad\" AFTER DELETE ON \"{t}\" BEGIN
               INSERT INTO change_log(entity,row_id,op,payload,at) VALUES('{t}', OLD.id, 'delete', '{{}}', {at}); END;",
            t = table
        );
        conn.execute_batch(&sql).map_err(internal)?;
    }
    Ok(())
}

// ---------- Shared helpers (S1 and S2 use them) ----------

/// Makes a new UUIDv7 id.
pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

fn unix_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Converts days from 1970-01-01 to (year, month, day).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Current instant in RFC 3339 UTC with milliseconds. Example: `2026-04-01T09:30:00.123Z`.
pub fn now() -> String {
    let ms = unix_millis();
    let secs = ms.div_euclid(1000);
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        s / 3600,
        (s / 60) % 60,
        s % 60,
        ms.rem_euclid(1000)
    )
}

/// Zones without daylight saving time that the settings accept: (name, offset from UTC in minutes).
const FIXED_ZONES: &[(&str, i64)] = &[
    ("UTC", 0),
    ("Etc/UTC", 0),
    ("Asia/Kolkata", 330),
    ("Asia/Calcutta", 330),
    ("Asia/Colombo", 330),
    ("Asia/Kathmandu", 345),
    ("Asia/Dhaka", 360),
    ("Asia/Karachi", 300),
    ("Asia/Dubai", 240),
    ("Asia/Singapore", 480),
];

/// Offset from UTC in minutes for a timezone setting.
/// Accepted values: a name in `FIXED_ZONES`, or a fixed offset such as `+05:30`, `-08:00`, `UTC+05:30`.
/// All accepted zones have no daylight saving time, so the offset is always correct. Other values give `None`.
pub fn tz_offset_minutes(tz: &str) -> Option<i64> {
    let tz = tz.trim();
    if let Some((_, minutes)) = FIXED_ZONES.iter().find(|(name, _)| *name == tz) {
        return Some(*minutes);
    }
    let rest = tz
        .strip_prefix("UTC")
        .or_else(|| tz.strip_prefix("GMT"))
        .unwrap_or(tz);
    let (sign, digits) = match rest.as_bytes().first()? {
        b'+' => (1, &rest[1..]),
        b'-' => (-1, &rest[1..]),
        _ => return None,
    };
    let (h, m) = digits.split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
    if h > 14 || m > 59 {
        return None;
    }
    Some(sign * (h * 60 + m))
}

/// Local date `YYYY-MM-DD` in the timezone of the org (`OrgSettings.timezone`).
pub fn local_date(tz: &str) -> String {
    // `save_settings` rejects unknown values. A bad stored value uses the India offset.
    let secs = unix_millis().div_euclid(1000) + tz_offset_minutes(tz).unwrap_or(330) * 60;
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// Runs a query and collects all rows.
pub fn query_all<T, P: rusqlite::Params>(
    conn: &Connection,
    sql: &str,
    p: P,
    f: impl FnMut(&rusqlite::Row) -> rusqlite::Result<T>,
) -> ApiResult<Vec<T>> {
    let mut st = conn.prepare_cached(sql).map_err(internal)?;
    let rows = st.query_map(p, f).map_err(internal)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(internal)
}

/// Maps "no rows" to `None`.
pub fn opt<T>(r: rusqlite::Result<T>) -> ApiResult<Option<T>> {
    r.optional().map_err(internal)
}

/// Reads the org settings. Gives `NotFound` before onboarding.
pub fn org_settings(conn: &Connection) -> ApiResult<OrgSettings> {
    let json: Option<String> = opt(conn.query_row(
        "SELECT value FROM org_setting WHERE id='org'",
        [],
        |r| r.get(0),
    ))?;
    match json {
        Some(j) => serde_json::from_str(&j).map_err(internal),
        None => Err(ApiError::NotFound("org settings".into())),
    }
}

/// Reads the display name of a user. An unknown id gives an empty string.
pub fn user_name(conn: &Connection, user_id: &str) -> String {
    conn.query_row("SELECT name FROM user WHERE id=?1", [user_id], |r| r.get(0))
        .unwrap_or_default()
}

/// Reads the role of an active user.
pub fn role_of(conn: &Connection, user_id: &str) -> ApiResult<RoleKind> {
    let role: Option<String> = opt(conn.query_row(
        "SELECT role FROM user WHERE id=?1 AND is_active=1",
        [user_id],
        |r| r.get(0),
    ))?;
    role.map(|r| rasidu_core::perm::parse_role(&r))
        .ok_or_else(|| ApiError::PermissionDenied("unknown or inactive user".into()))
}

/// Permission check. Use the constants in `rasidu_core::perm`. Returns the role of the user.
pub fn require_perm(conn: &Connection, ctx: &Ctx, perm: &str) -> ApiResult<RoleKind> {
    let role = role_of(conn, &ctx.user_id)?;
    if rasidu_core::perm::has_permission(role, perm) {
        Ok(role)
    } else {
        Err(ApiError::PermissionDenied(perm.to_string()))
    }
}

/// Writes one audit-log row. Call it in the transaction of the change.
pub fn audit(
    tx: &Connection,
    ctx: &Ctx,
    entity: &str,
    id: &str,
    action: &str,
    before_json: &str,
    after_json: &str,
) -> ApiResult<()> {
    let at = now();
    tx.execute(
        "INSERT INTO audit_log(id,at,user_id,actor_name,store_id,entity,entity_id,action,before_json,after_json,created_at,updated_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?2,?2)",
        params![new_id(), at, ctx.user_id, user_name(tx, &ctx.user_id), ctx.store_id, entity, id, action, before_json, after_json],
    )
    .map_err(internal)?;
    Ok(())
}

/// Takes the next number of a gap-free series (`bill_series`). Call it in a transaction.
/// `kind`: 'SALE', 'CREDIT_NOTE', 'DEBIT_NOTE', 'TRANSFER'. `fy`: label such as "2526".
pub fn next_number(tx: &Connection, store_id: &str, kind: &str, fy: &str) -> ApiResult<i64> {
    let at = now();
    tx.execute(
        "INSERT INTO bill_series(id,store_id,kind,fy,next_no,created_at,updated_at) VALUES(?1,?2,?3,?4,1,?5,?5)
         ON CONFLICT(store_id,kind,fy) DO NOTHING",
        params![new_id(), store_id, kind, fy, at],
    )
    .map_err(internal)?;
    let no: i64 = tx
        .query_row(
            "SELECT next_no FROM bill_series WHERE store_id=?1 AND kind=?2 AND fy=?3",
            params![store_id, kind, fy],
            |r| r.get(0),
        )
        .map_err(internal)?;
    tx.execute(
        "UPDATE bill_series SET next_no=next_no+1, updated_at=?4 WHERE store_id=?1 AND kind=?2 AND fy=?3",
        params![store_id, kind, fy, at],
    )
    .map_err(internal)?;
    Ok(no)
}

/// Appends one stock movement and changes `lot.qty` by the same delta. Returns the new lot quantity.
/// The caller does the negative-stock check. Call it in a transaction.
#[allow(clippy::too_many_arguments)]
pub fn move_stock(
    tx: &Connection,
    ctx: &Ctx,
    lot_id: &str,
    qty_delta: Milli,
    reason: &str,
    ref_id: &str,
    ref_no: &str,
    note: &str,
) -> ApiResult<Milli> {
    let at = now();
    let row: Option<(String, String, i64)> = opt(tx.query_row(
        "SELECT store_id, product_id, qty FROM lot WHERE id=?1",
        [lot_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ))?;
    let (store_id, product_id, qty) =
        row.ok_or_else(|| ApiError::NotFound(format!("lot {lot_id}")))?;
    tx.execute(
        "INSERT INTO stock_movement(id,at,store_id,lot_id,product_id,reason,qty_delta,ref_id,ref_no,note,user_id,created_at,updated_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?2,?2)",
        params![new_id(), at, store_id, lot_id, product_id, reason, qty_delta, ref_id, ref_no, note, ctx.user_id],
    )
    .map_err(internal)?;
    tx.execute(
        "UPDATE lot SET qty=qty+?2, updated_at=?3 WHERE id=?1",
        params![lot_id, qty_delta, at],
    )
    .map_err(internal)?;
    Ok(qty + qty_delta)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_and_triggers() {
        let db = Db::open_in_memory().unwrap();
        db.with_tx(|tx| {
            let at = now();
            tx.execute(
                "INSERT INTO user(id,name,username,password_hash,pin_hash,role,created_at,updated_at) VALUES('u1','A','a','SECRET','PINSECRET','Owner',?1,?1)",
                [&at],
            )
            .map_err(internal)?;
            tx.execute("UPDATE user SET name='B' WHERE id='u1'", []).map_err(internal)?;
            tx.execute("DELETE FROM user WHERE id='u1'", []).map_err(internal)?;
            let rows: Vec<(String, String)> = {
                let mut st = tx.prepare("SELECT op, payload FROM change_log WHERE entity='user' ORDER BY seq").map_err(internal)?;
                let r = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(internal)?;
                r.collect::<Result<_, _>>().map_err(internal)?
            };
            assert_eq!(rows.len(), 3);
            assert_eq!(rows[0].0, "upsert");
            assert!(rows[1].1.contains("\"name\":\"B\""));
            assert!(!rows[0].1.contains("SECRET"));
            assert_eq!(rows[2], ("delete".to_string(), "{}".to_string()));
            // Each business table has the three triggers.
            let tables: i64 = tx
                .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'product_fts%' AND name NOT IN ('change_log','idempotency_key')", [], |r| r.get(0))
                .map_err(internal)?;
            let triggers: i64 = tx.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='trigger' AND name LIKE 'cl_%'", [], |r| r.get(0)).map_err(internal)?;
            assert!(tables > 40);
            assert_eq!(triggers, tables * 3);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn version_1_database_upgrades() {
        // Make a version 1 database with one product, then run the migrations.
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        create_change_log_triggers(&conn).unwrap();
        conn.execute_batch("PRAGMA user_version = 1").unwrap();
        conn.execute("INSERT INTO product(id,name,generic_name,sku,created_at,updated_at) VALUES('p1','Cough Syrup','Dextromethorphan','CS1','t','t')", []).unwrap();
        migrate(&mut conn).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let find = |q: &str| -> i64 {
            conn.query_row(
                "SELECT COUNT(*) FROM product_fts WHERE product_fts MATCH ?1",
                [q],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(find("\"syr\"*"), 1);
        assert_eq!(find("\"dextro\"*"), 1);
        // The triggers keep the index current.
        conn.execute("UPDATE product SET name='Honey' WHERE id='p1'", [])
            .unwrap();
        assert_eq!((find("\"syr\"*"), find("\"hon\"*")), (0, 1));
        conn.execute("DELETE FROM product WHERE id='p1'", [])
            .unwrap();
        assert_eq!(find("\"hon\"*"), 0);
        let old: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name='product_store_setting'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(old, 0);
        // The search tables have no change_log rows.
        let logged: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM change_log WHERE entity LIKE 'product_fts%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(logged, 0);
        // A second run does nothing.
        migrate(&mut conn).unwrap();
    }

    #[test]
    fn quick_check_is_ok_after_a_write_from_a_second_connection() {
        let dir = std::env::temp_dir().join(format!("rasidu-s1-{}-fts-cache", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rasidu.db");
        let db = Db::open(&path).unwrap();
        let other = Connection::open(&path).unwrap();
        let check = || {
            db.with_conn(|c| {
                c.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))
                    .map_err(internal)
            })
            .unwrap()
        };
        for (id, name) in [("p1", "Soap"), ("p2", "Soda")] {
            other
                .execute(
                    "INSERT INTO product(id,name,created_at,updated_at) VALUES(?1,?2,'t','t')",
                    [id, name],
                )
                .unwrap();
            assert_eq!(check(), "ok");
        }
    }

    #[test]
    fn version_2_database_upgrades_to_store_locations() {
        // Make a version 2 database with data, then run the migrations.
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.execute_batch(SCHEMA_V2).unwrap();
        create_change_log_triggers(&conn).unwrap();
        conn.execute_batch("PRAGMA user_version = 2").unwrap();
        conn.execute_batch(
            "INSERT INTO store(id,name,created_at,updated_at) VALUES('s1','S','t','t');
             INSERT INTO product(id,name,rack,created_at,updated_at) VALUES('p1','Soap','A1','t','t');",
        )
        .unwrap();
        migrate(&mut conn).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        // The old data is there. The new tables work and write to the change_log.
        let rack: String = conn
            .query_row("SELECT rack FROM product WHERE id='p1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rack, "A1");
        conn.execute_batch(
            "INSERT INTO location_unit(id,store_id,name,short_code,row_count,col_count,created_at,updated_at) VALUES('u1','s1','Cabinet 1','Cab 1',1,1,'t','t');
             INSERT INTO location_bin(id,store_id,unit_id,code,row_no,col_no,created_at,updated_at) VALUES('b1','s1','u1','A1',0,0,'t','t');
             INSERT INTO product_location(id,store_id,product_id,bin_id,is_primary,created_at,updated_at) VALUES('l1','s1','p1','b1',1,'t','t');",
        )
        .unwrap();
        for entity in ["location_unit", "location_bin", "product_location"] {
            let logged: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM change_log WHERE entity=?1 AND op='upsert'",
                    [entity],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(logged, 1, "{entity}");
        }
        // The unique rules of the tables.
        let dup_code = conn.execute("INSERT INTO location_unit(id,store_id,name,short_code,row_count,col_count,created_at,updated_at) VALUES('u2','s1','X','cab 1',1,1,'t','t')", []);
        assert!(dup_code.is_err());
        let two_primary = conn.execute_batch(
            "INSERT INTO location_bin(id,store_id,unit_id,code,row_no,col_no,created_at,updated_at) VALUES('b2','s1','u1','A2',0,1,'t','t');
             INSERT INTO product_location(id,store_id,product_id,bin_id,is_primary,created_at,updated_at) VALUES('l2','s1','p1','b2',1,'t','t');",
        );
        assert!(two_primary.is_err());
        // A deleted unit frees its short code.
        conn.execute("UPDATE location_unit SET deleted_at='t' WHERE id='u1'", [])
            .unwrap();
        conn.execute("INSERT INTO location_unit(id,store_id,name,short_code,row_count,col_count,created_at,updated_at) VALUES('u3','s1','X','Cab 1',1,1,'t','t')", []).unwrap();
        migrate(&mut conn).unwrap();
    }

    #[test]
    fn version_4_database_upgrades_to_custom_fields() {
        // Make a version 4 database with one product, then run the migrations.
        let mut conn = Connection::open_in_memory().unwrap();
        for sql in [SCHEMA_V1, SCHEMA_V2, SCHEMA_V3, SCHEMA_V4] {
            conn.execute_batch(sql).unwrap();
        }
        create_change_log_triggers(&conn).unwrap();
        conn.execute_batch("PRAGMA user_version = 4").unwrap();
        conn.execute("INSERT INTO product(id,name,sku,created_at,updated_at) VALUES('p1','Lipstick Matte','LIP-1','t','t')", []).unwrap();
        migrate(&mut conn).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let find = |q: &str| -> Vec<String> {
            let mut st = conn
                .prepare("SELECT m.product_id FROM product_fts JOIN product_fts_map m ON m.id=product_fts.rowid WHERE product_fts MATCH ?1 ORDER BY product_fts.rank")
                .unwrap();
            let rows = st.query_map([q], |r| r.get::<_, String>(0)).unwrap();
            rows.collect::<Result<_, _>>().unwrap()
        };
        // The old product is in the new index.
        assert_eq!(find("\"lip\"*"), vec!["p1"]);
        conn.execute_batch(
            "INSERT INTO product(id,name,sku,created_at,updated_at) VALUES('p2','Ruby Hair Oil','RHO','t','t');
             INSERT INTO custom_field_def(id,key,label,field_type,searchable,created_at,updated_at) VALUES('f1','custom.colour','Colour','text',1,'t','t');
             INSERT INTO custom_field_def(id,key,label,field_type,created_at,updated_at) VALUES('f2','custom.size','Size','text','t','t');
             INSERT INTO product_custom_value(id,product_id,field_id,value,created_at,updated_at) VALUES('v1','p1','f1','Ruby Red','t','t');
             INSERT INTO product_custom_value(id,product_id,field_id,value,created_at,updated_at) VALUES('v2','p1','f2','Large','t','t');",
        )
        .unwrap();
        // A custom match ranks after a name match. A field that is not searchable is not in the index.
        assert_eq!(find("\"ruby\"*"), vec!["p2", "p1"]);
        assert!(find("\"large\"*").is_empty());
        // Value change, field change, and value delete keep the index current.
        conn.execute(
            "UPDATE product_custom_value SET value='Nude' WHERE id='v1'",
            [],
        )
        .unwrap();
        assert_eq!(
            (find("\"ruby\"*"), find("\"nude\"*")),
            (vec!["p2".to_string()], vec!["p1".to_string()])
        );
        conn.execute("UPDATE custom_field_def SET searchable=1 WHERE id='f2'", [])
            .unwrap();
        assert_eq!(find("\"large\"*"), vec!["p1"]);
        conn.execute("UPDATE custom_field_def SET is_active=0 WHERE id='f1'", [])
            .unwrap();
        assert!(find("\"nude\"*").is_empty());
        conn.execute("UPDATE custom_field_def SET is_active=1 WHERE id='f1'", [])
            .unwrap();
        conn.execute("UPDATE product SET name='Gloss' WHERE id='p1'", [])
            .unwrap();
        assert_eq!(find("\"nude\"*"), vec!["p1"]);
        conn.execute("DELETE FROM product_custom_value WHERE id='v1'", [])
            .unwrap();
        assert!(find("\"nude\"*").is_empty());
        // Only one key for each field, and one value for each product and field.
        assert!(conn.execute("INSERT INTO custom_field_def(id,key,label,field_type,created_at,updated_at) VALUES('f3','custom.colour','C','text','t','t')", []).is_err());
        assert!(conn.execute("INSERT INTO product_custom_value(id,product_id,field_id,value,created_at,updated_at) VALUES('v3','p1','f2','S','t','t')", []).is_err());
        // A date field cannot be searchable.
        assert!(conn.execute("INSERT INTO custom_field_def(id,key,label,field_type,searchable,created_at,updated_at) VALUES('f4','custom.d','D','date',1,'t','t')", []).is_err());
        // The new tables write to the change_log. The search tables do not.
        conn.execute_batch(
            "INSERT INTO store(id,name,created_at,updated_at) VALUES('s1','S','t','t');
             INSERT INTO bulk_edit_batch(id,store_id,kind,user_id,at,created_at,updated_at) VALUES('b1','s1','BULK_EDIT','u1','t','t','t');
             INSERT INTO bulk_edit_change(id,batch_id,product_id,column_id,old_value,new_value,created_at,updated_at) VALUES('c1','b1','p1','price','1','2','t','t');",
        )
        .unwrap();
        for entity in [
            "custom_field_def",
            "product_custom_value",
            "bulk_edit_batch",
            "bulk_edit_change",
        ] {
            let logged: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM change_log WHERE entity=?1",
                    [entity],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(logged > 0, "{entity}");
        }
        let fts_logged: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM change_log WHERE entity LIKE 'product_fts%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fts_logged, 0);
        // Only one revert for each batch.
        conn.execute_batch(
            "INSERT INTO bulk_edit_batch(id,store_id,kind,user_id,at,revert_of,created_at,updated_at) VALUES('b2','s1','REVERT','u1','t','b1','t','t');",
        )
        .unwrap();
        assert!(conn.execute("INSERT INTO bulk_edit_batch(id,store_id,kind,user_id,at,revert_of,created_at,updated_at) VALUES('b3','s1','REVERT','u1','t','b1','t','t')", []).is_err());
        let check: String = conn
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(check, "ok");
        migrate(&mut conn).unwrap();
    }

    #[test]
    fn version_5_database_upgrades_to_default_sell_unit() {
        // Make a version 5 database with one product and one sale line, then run the migrations.
        let mut conn = Connection::open_in_memory().unwrap();
        for sql in [SCHEMA_V1, SCHEMA_V2, SCHEMA_V3, SCHEMA_V4, SCHEMA_V5] {
            conn.execute_batch(sql).unwrap();
        }
        create_change_log_triggers(&conn).unwrap();
        conn.execute_batch("PRAGMA user_version = 5").unwrap();
        conn.execute("INSERT INTO product(id,name,base_unit,rack,created_at,updated_at) VALUES('p1','Vitamin E','capsule','B2','t','t')", []).unwrap();
        migrate(&mut conn).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        // The old product keeps its data and gets an empty default unit (= the shop setting).
        let (rack, unit): (String, String) = conn
            .query_row(
                "SELECT rack, default_unit FROM product WHERE id='p1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((rack.as_str(), unit.as_str()), ("B2", ""));
        // The new columns are in the change_log payload.
        conn.execute("UPDATE product SET default_unit='strip' WHERE id='p1'", [])
            .unwrap();
        let payload: String = conn
            .query_row(
                "SELECT payload FROM change_log WHERE entity='product' ORDER BY seq DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(payload.contains("\"default_unit\":\"strip\""), "{payload}");
        let sale_line_cols: String = conn
            .query_row(
                "SELECT group_concat(name) FROM pragma_table_info('sale_line')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(sale_line_cols.contains("unit_qty"));
        let trigger: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name='cl_sale_line_ai'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(trigger.contains("unit_qty"));
        let check: String = conn
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(check, "ok");
        migrate(&mut conn).unwrap();
    }

    #[test]
    fn version_5_database_upgrades_to_product_photos() {
        // Make a version 5 database with one product, then run the migrations.
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        for sql in [SCHEMA_V1, SCHEMA_V2, SCHEMA_V3, SCHEMA_V4, SCHEMA_V5] {
            conn.execute_batch(sql).unwrap();
        }
        create_change_log_triggers(&conn).unwrap();
        conn.execute_batch("PRAGMA user_version = 5").unwrap();
        conn.execute("INSERT INTO product(id,name,sku,created_at,updated_at) VALUES('p1','Amlip 2.5','266','t','t')", []).unwrap();
        migrate(&mut conn).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        // The old product is there, and the search index still finds it.
        let found: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM product_fts WHERE product_fts MATCH '\"aml\"*'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(found, 1);
        conn.execute_batch(
            "INSERT INTO product_photo(id,product_id,file,sort_order,is_main,created_at,updated_at) VALUES('f1','p1','f1.jpg',0,1,'t','t');
             INSERT INTO product_photo(id,product_id,file,sort_order,source,created_at,updated_at) VALUES('f2','p1','f2.jpg',1,'stocktake:a','t','t');",
        )
        .unwrap();
        // The new table writes to the change_log (the record syncs).
        let logged: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM change_log WHERE entity='product_photo' AND op='upsert'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(logged, 2);
        // One main photo for each product, and one row for each imported source photo.
        assert!(conn.execute("INSERT INTO product_photo(id,product_id,file,is_main,created_at,updated_at) VALUES('f3','p1','f3.jpg',1,'t','t')", []).is_err());
        assert!(conn.execute("INSERT INTO product_photo(id,product_id,file,source,created_at,updated_at) VALUES('f4','p1','f4.jpg','stocktake:a','t','t')", []).is_err());
        // A photo needs a product. A deleted product takes its photo rows with it.
        assert!(conn.execute("INSERT INTO product_photo(id,product_id,file,created_at,updated_at) VALUES('f5','nope','f5.jpg','t','t')", []).is_err());
        conn.execute("DELETE FROM product WHERE id='p1'", [])
            .unwrap();
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM product_photo", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
        let deleted: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM change_log WHERE entity='product_photo' AND op='delete'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(deleted, 2);
        let check: String = conn
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(check, "ok");
        migrate(&mut conn).unwrap();
    }

    #[test]
    fn timezone_values() {
        assert_eq!(tz_offset_minutes("Asia/Kolkata"), Some(330));
        assert_eq!(tz_offset_minutes("UTC"), Some(0));
        assert_eq!(tz_offset_minutes("+05:30"), Some(330));
        assert_eq!(tz_offset_minutes("UTC-08:00"), Some(-480));
        assert_eq!(tz_offset_minutes("America/New_York"), None);
        assert_eq!(tz_offset_minutes("+5"), None);
        assert_eq!(tz_offset_minutes(""), None);
    }

    #[test]
    fn time_format() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
        assert_eq!(now().len(), 24);
        assert_eq!(local_date("Asia/Kolkata").len(), 10);
    }

    #[test]
    fn series_is_gap_free() {
        let db = Db::open_in_memory().unwrap();
        db.with_tx(|tx| {
            let at = now();
            tx.execute(
                "INSERT INTO store(id,name,created_at,updated_at) VALUES('s1','S',?1,?1)",
                [&at],
            )
            .map_err(internal)?;
            assert_eq!(next_number(tx, "s1", "SALE", "2526")?, 1);
            assert_eq!(next_number(tx, "s1", "SALE", "2526")?, 2);
            assert_eq!(next_number(tx, "s1", "SALE", "2627")?, 1);
            Ok(())
        })
        .unwrap();
    }
}
