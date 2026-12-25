use super::*;
use std::collections::HashSet;

impl MigrationEngine {
    /// 按迁移实际使用的限定名比较所有源表和映射后的所有目标表，避免后处理的源表先被清空。
    pub(super) async fn reject_overlapping_tables(
        &self,
        source: &ConnectionProfile,
        source_schema: Option<&str>,
        target: &ConnectionProfile,
        target_schema: Option<&str>,
        tables: &[TableAssessment],
    ) -> ZqlResult<()> {
        let key = |name: &str| object_key(source, name);
        let names: HashSet<_> = tables.iter().map(|t| key(&t.source_name)).collect();
        if !tables.iter().any(|t| names.contains(&key(&t.target_name))) {
            return Ok(());
        }
        let same = if source.db_type == DbType::Sqlite && target.db_type == DbType::Sqlite {
            let src = self.sqlite_file(source.id, source_schema).await?;
            let dst = self.sqlite_file(target.id, target_schema).await?;
            match (src, dst) {
                (Some(a), Some(b)) => same_file(&a, &b)?,
                (None, None) => source.id == target.id,
                _ => false,
            }
        } else if same_database(source, target) {
            let src = self.effective_schema(source.id, source_schema).await?;
            let dst = self.effective_schema(target.id, target_schema).await?;
            match (src, dst) {
                (Some(a), Some(b)) => key(&a) == key(&b),
                // 无法解析默认 Schema 时不能排除同源。
                _ => true,
            }
        } else {
            false
        };
        if same {
            return Err(ZqlError::bad_request(
                MigrationMsg::OverlappingTables.text(),
            ));
        }
        Ok(())
    }

    async fn effective_schema(&self, id: i64, schema: Option<&str>) -> ZqlResult<Option<String>> {
        if let Some(name) = schema.map(str::trim).filter(|s| !s.is_empty()) {
            return Ok(Some(name.to_owned()));
        }
        let pooled = self.engine.pools.borrow(id).await?;
        pooled.session().current_namespace().await
    }

    async fn sqlite_file(&self, id: i64, schema: Option<&str>) -> ZqlResult<Option<PathBuf>> {
        let name = schema
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("main");
        let pooled = self.engine.pools.borrow(id).await?;
        let result = pooled
            .session()
            .execute_query("PRAGMA database_list", &[], 0, 30, CancellationToken::new())
            .await?;
        for row in result.rows {
            if let [_, CellValue::String(ns), CellValue::String(path)] = row.as_slice()
                && ns.eq_ignore_ascii_case(name)
            {
                return Ok((!path.is_empty()).then(|| PathBuf::from(path.as_ref())));
            }
        }
        Err(ZqlError::bad_request(
            MigrationMsg::SqliteFileUndetermined.text(),
        ))
    }
}

pub(super) fn object_key(connection: &ConnectionProfile, name: &str) -> String {
    match connection.db_type {
        DbType::PostgreSql | DbType::Oracle | DbType::OceanBaseOracle => name.to_owned(),
        DbType::H2
            if !connection
                .jdbc_url
                .to_ascii_uppercase()
                .contains("CASE_INSENSITIVE_IDENTIFIERS=TRUE") =>
        {
            name.to_owned()
        }
        _ => name.to_ascii_lowercase(),
    }
}

fn same_file(a: &Path, b: &Path) -> ZqlResult<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let a = a.metadata().map_err(io_err)?;
        let b = b.metadata().map_err(io_err)?;
        Ok(a.dev() == b.dev() && a.ino() == b.ino())
    }
    #[cfg(not(unix))]
    {
        Ok(a.canonicalize().map_err(io_err)? == b.canonicalize().map_err(io_err)?)
    }
}

fn same_database(a: &ConnectionProfile, b: &ConnectionProfile) -> bool {
    if a.id == b.id || a.jdbc_url.trim() == b.jdbc_url.trim() {
        return true;
    }
    if a.db_type == DbType::H2 && b.db_type == DbType::H2 {
        return a.jdbc_url.split(';').next() == b.jdbc_url.split(';').next();
    }
    let (Some(left), Some(right)) = (
        zql_engine::parse_endpoint(a.db_type, &a.jdbc_url),
        zql_engine::parse_endpoint(b.db_type, &b.jdbc_url),
    ) else {
        return false;
    };
    left.host.eq_ignore_ascii_case(&right.host)
        && left.port == right.port
        && (a.db_type.is_mysql_compatible()
            || a.db_type == DbType::ClickHouse
            || left.database.eq_ignore_ascii_case(&right.database))
}
