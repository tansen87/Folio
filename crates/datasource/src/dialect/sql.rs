use sqlparser::ast::Statement;
use sqlparser::parser::Parser;

pub fn count_sql(sql: &str) -> String {
  format!("select count(*) from ({sql}) ____")
}

/// Wrap `sql` for paging.
///
/// `order_by` sorts the **result set** (the body of an `order by`, see
/// [`crate::dialect::Connection::paging_query`]), so a grid header sort also works on statements
/// that already order or aggregate internally - the outer select exposes exactly the column
/// names the grid shows.
pub fn limit_sql(sql: &str, limit: Option<usize>, offset: Option<usize>, order_by: &str) -> String {
  let mut sql = format!("select * from ({sql}) ____");
  if !order_by.trim().is_empty() {
    sql = format!("{sql} order by {order_by}");
  }
  if let Some(limit) = limit {
    sql = format!("{sql} limit {limit}");
  }
  if let Some(offset) = offset {
    sql = format!("{sql} offset {offset}");
  }
  sql
}

pub fn count_stmt(dialect: &str, stmt: &Statement) -> Option<String> {
  let dialect = convert_dialect(dialect);
  let dialect = &*dialect;
  match stmt {
    Statement::Query(query) => {
      if let Some(ref with) = query.with {
        let mut tmp = query.clone();
        let tmp = tmp.as_mut();
        tmp.with = None;

        let count_sql = count_sql(&tmp.to_string());
        let stmts = Parser::parse_sql(dialect, &count_sql).ok()?;
        let stmt = stmts.into_iter().next()?;

        if let Statement::Query(mut tmp) = stmt {
          tmp.with = Some(with.clone());
          Some(tmp.to_string())
        } else {
          None
        }
      } else {
        Some(count_sql(&query.to_string()))
      }
    }
    _ => None,
  }
}

pub fn first_stmt(dialect: &str, sql: &str) -> Option<Statement> {
  let dialect = convert_dialect(dialect);
  let dialect = &*dialect;
  Parser::parse_sql(dialect, sql).ok().and_then(|t| {
    if t.len() == 1 {
      Some(t[0].clone())
    } else {
      None
    }
  })
}

pub fn limit_stmt(
  dialect: &str,
  stmt: &Statement,
  limit: Option<usize>,
  offset: Option<usize>,
  order_by: &str,
) -> Option<String> {
  // Nothing to add: leave the statement verbatim instead of paying for a wrapper scan.
  if limit.is_none() && offset.is_none() && order_by.trim().is_empty() {
    return None;
  }

  let dialect = convert_dialect(dialect);
  let dialect = &*dialect;
  match stmt {
    Statement::Query(query) => {
      if let Some(ref with) = query.with {
        let mut tmp = query.clone();
        let tmp = tmp.as_mut();
        tmp.with = None;

        let limit_sql = limit_sql(&tmp.to_string(), limit, offset, order_by);
        let stmts = Parser::parse_sql(dialect, &limit_sql).ok()?;
        let stmt = stmts.into_iter().next()?;

        if let Statement::Query(mut tmp) = stmt {
          tmp.with = Some(with.clone());
          Some(tmp.to_string())
        } else {
          None
        }
      } else {
        Some(limit_sql(&query.to_string(), limit, offset, order_by))
      }
    }
    _ => None,
  }
}

fn convert_dialect(d: &str) -> Box<dyn sqlparser::dialect::Dialect> {
  match d {
    "duckdb" => Box::new(sqlparser::dialect::DuckDbDialect {}),
    _ => Box::new(sqlparser::dialect::GenericDialect {}),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn parse(sql: &str) -> Statement {
    first_stmt("duckdb", sql).expect("statement parses")
  }

  #[test]
  fn order_by_goes_on_the_wrapper() {
    let sql = limit_sql("select a from t", Some(500), Some(1000), r#""a" desc"#);
    assert_eq!(
      sql,
      r#"select * from (select a from t) ____ order by "a" desc limit 500 offset 1000"#
    );
  }

  #[test]
  fn order_by_without_paging_still_wraps() {
    let sql = limit_sql("select a from t", None, None, "\"a\" asc");
    assert_eq!(
      sql,
      r#"select * from (select a from t) ____ order by "a" asc"#
    );
  }

  #[test]
  fn limit_stmt_is_none_when_nothing_to_add() {
    let stmt = parse("select a from t");
    assert_eq!(limit_stmt("duckdb", &stmt, None, None, ""), None);
    assert!(limit_stmt("duckdb", &stmt, None, None, "\"a\" asc").is_some());
  }

  #[test]
  fn limit_stmt_sorts_a_with_query_outside_the_cte() {
    let stmt = parse("with c as (select 1 as a) select a from c");
    let sorted = limit_stmt("duckdb", &stmt, Some(10), Some(0), "a desc").expect("wrapped");
    // The statement is re-printed by sqlparser, so compare case-insensitively.
    let lower = sorted.to_lowercase();
    assert!(lower.starts_with("with c"), "CTE must stay, got: {sorted}");
    assert!(lower.contains("order by a desc"), "got: {sorted}");
    assert!(lower.contains("limit 10"), "got: {sorted}");
  }
}
