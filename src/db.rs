//! One synchronous storage boundary. The service runs it on its blocking worker,
//! serializing operations on one session (including the session-local login tables).
use anyhow::{Result, anyhow, bail, ensure};
use rusqlite::types::{FromSql, ToSqlOutput, Value};
use tokio::runtime::Handle;
use tokio_postgres::{
    Client,
    config::{Host, SslMode},
    types::{ToSql, Type},
};

type Args<'a> = &'a [&'a dyn rusqlite::ToSql];
pub enum Connection {
    SQLite(rusqlite::Connection),
    Postgres(Client),
}

pub struct Row(pub Vec<Value>);
impl Row {
    pub fn get<T: FromSql>(&self, i: usize) -> Result<T> {
        let v = self.0.get(i).ok_or_else(|| anyhow!("Missing column"))?;
        Ok(T::column_result(v.into())?)
    }
}

// Only static application SQL uses this small dialect. Values always travel
// separately via the driver. Placeholders are either sequential or all numbered.
fn pg_sql(sql: &str) -> String {
    let mut counter = 0;
    let mut chunks = sql.split('?');
    let mut out = chunks.next().unwrap_or_default().to_owned();
    for chunk in chunks {
        out.push('$');
        if !chunk.starts_with(|c: char| c.is_ascii_digit()) {
            counter += 1;
            out.push_str(&counter.to_string());
        }
        out.push_str(chunk);
    }
    out.replace(
        "unixepoch()",
        "floor(extract(epoch from statement_timestamp()))::bigint",
    )
}

fn bind(args: Args) -> Result<Vec<Box<dyn ToSql + Sync>>> {
    args.iter()
        .map(|arg| -> Result<Box<dyn ToSql + Sync>> {
            let val = match arg.to_sql()? {
                ToSqlOutput::Owned(v) => v,
                ToSqlOutput::Borrowed(v) => v.into(),
                _ => bail!("Unsupported parameter"),
            };
            Ok(match val {
                Value::Text(s) => Box::new(s),
                Value::Integer(n) => Box::new(n),
                Value::Blob(b) => Box::new(b),
                Value::Null => Box::new(None::<String>),
                _ => bail!("Unsupported value"),
            })
        })
        .collect()
}

fn pg_row(row: tokio_postgres::Row) -> Result<Row> {
    let mut values = Vec::new();
    for (i, c) in row.columns().iter().enumerate() {
        values.push(
            match *c.type_() {
                Type::INT8 => row.try_get::<_, Option<i64>>(i)?.map(Value::Integer),
                Type::BOOL => row
                    .try_get::<_, Option<bool>>(i)?
                    .map(|b| Value::Integer(i64::from(b))),
                Type::TEXT | Type::VARCHAR => row.try_get::<_, Option<String>>(i)?.map(Value::Text),
                _ => bail!("Unsupported column type"),
            }
            .unwrap_or(Value::Null),
        )
    }
    Ok(Row(values))
}

impl Connection {
    pub fn is_pg(&self) -> bool {
        matches!(self, Self::Postgres(_))
    }

    pub fn postgres() -> Result<Self> {
        let url = std::env::var("SHARILLA_POSTGRES_URL")
            .map_err(|_| anyhow!("Set SHARILLA_POSTGRES_URL"))?;
        let mut cfg = url
            .parse::<tokio_postgres::Config>()
            .map_err(|_| anyhow!("Invalid PostgreSQL connection settings"))?;
        cfg.connect_timeout(std::time::Duration::from_secs(8));
        let local = cfg.get_hosts().iter().all(|h| match h {
            Host::Tcp(host) => host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback()),
            #[cfg(unix)]
            Host::Unix(_) => true,
        }) && cfg.get_hostaddrs().iter().all(|ip| ip.is_loopback());
        if !local {
            ensure!(
                cfg.get_ssl_mode() != SslMode::Disable,
                "Remote PostgreSQL requires TLS"
            );
            cfg.ssl_mode(SslMode::Require);
        }
        let mut roots = rustls::RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        // Use the same ring backend as Lode and reqwest on Windows.
        #[allow(deprecated)] // ring has no post-quantum key exchange.
        let provider = rustls::crypto::ring::default_provider();
        let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(provider))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let tls = tokio_postgres_rustls::MakeRustlsConnect::new(config);
        let (client, driver) = Handle::current().block_on(cfg.connect(tls)).map_err(|_| {
            anyhow!("Cannot connect to PostgreSQL. Verify the server, credentials and TLS settings")
        })?;
        tokio::spawn(async move {
            let _ = driver.await;
        });
        // Process exit can precede PostgreSQL noticing the closed socket.
        // Wait for the session lock, without changing timeouts for later work.
        let acquire = client.batch_execute(
            "SET search_path=public;
             BEGIN;
             SET LOCAL lock_timeout='2s';
             SELECT pg_advisory_lock(738144031);
             COMMIT;",
        );
        if let Err(error) = Handle::current().block_on(acquire) {
            if error.code() == Some(&tokio_postgres::error::SqlState::LOCK_NOT_AVAILABLE) {
                bail!("Another SHARillA process owns the database");
            }
            return Err(error.into());
        }
        Ok(Self::Postgres(client))
    }

    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        match self {
            Self::SQLite(db) => db.execute_batch(sql)?,
            Self::Postgres(db) => Handle::current().block_on(db.batch_execute(sql))?,
        }
        Ok(())
    }

    pub fn execute(&self, sql: &str, args: Args) -> Result<usize> {
        match self {
            Self::SQLite(db) => Ok(db.prepare_cached(sql)?.execute(args)?),
            Self::Postgres(db) => {
                let values = bind(args)?;
                let refs = values.iter().map(|p| p.as_ref()).collect::<Vec<_>>();
                Ok(Handle::current().block_on(db.execute(&pg_sql(sql), &refs))? as usize)
            }
        }
    }

    pub fn query(&self, sql: &str, args: Args) -> Result<Vec<Row>> {
        match self {
            Self::SQLite(db) => {
                let mut stmt = db.prepare_cached(sql)?;
                let size = stmt.column_count();
                Ok(stmt
                    .query_map(args, |r| {
                        (0..size)
                            .map(|i| r.get(i))
                            .collect::<rusqlite::Result<_>>()
                            .map(Row)
                    })?
                    .collect::<rusqlite::Result<_>>()?)
            }
            Self::Postgres(db) => {
                let values = bind(args)?;
                let refs = values.iter().map(|p| p.as_ref()).collect::<Vec<_>>();
                Handle::current()
                    .block_on(db.query(&pg_sql(sql), &refs))?
                    .into_iter()
                    .map(pg_row)
                    .collect()
            }
        }
    }

    pub fn collect<T, C: FromIterator<T>>(
        &self,
        sql: &str,
        args: Args,
        f: impl FnMut(&Row) -> Result<T>,
    ) -> Result<C> {
        self.query(sql, args)?.iter().map(f).collect()
    }
    pub fn optional<T>(
        &self,
        sql: &str,
        args: Args,
        f: impl FnOnce(&Row) -> Result<T>,
    ) -> Result<Option<T>> {
        self.query(sql, args)?.first().map(f).transpose()
    }
    pub fn query_row<T>(
        &self,
        sql: &str,
        args: Args,
        f: impl FnOnce(&Row) -> Result<T>,
    ) -> Result<T> {
        self.optional(sql, args, f)?
            .ok_or_else(|| anyhow!("Missing row"))
    }

    pub fn transaction(&mut self) -> Result<Transaction<'_>> {
        self.execute_batch(if self.is_pg() {
            "BEGIN ISOLATION LEVEL REPEATABLE READ"
        } else {
            "BEGIN IMMEDIATE"
        })?;
        Ok(Transaction {
            db: self,
            committed: false,
        })
    }
}

pub struct Transaction<'a> {
    db: &'a Connection,
    committed: bool,
}
impl std::ops::Deref for Transaction<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.db
    }
}
impl Transaction<'_> {
    pub fn commit(mut self) -> Result<()> {
        self.db.execute_batch("COMMIT")?;
        self.committed = true;
        Ok(())
    }
}
impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.db.execute_batch("ROLLBACK");
        }
    }
}
