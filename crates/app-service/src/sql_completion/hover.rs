//! SQL hover hints (a P2-6 add-on), replacing Monaco's built-in hover.
//!
//! §5.6 of the migration plan marks hover as "build it yourself": Monaco shipped type and
//! keyword docs, while Kit's editor only offers a `HoverProvider` trait (see
//! `gpui-base::input::editor::lsp::hover`) and expects the content from us.
//!
//! No LSP server here. Instead this reuses the two datasets completion already holds:
//!
//! | At the caret | Shown |
//! | --- | --- |
//! | `users` / `main.users` | database and columns of the table |
//! | `email` in `select u.email` | column type and owning table |
//! | `count(` | function name (DuckDB builtin) |
//! | `select` | keyword |
//! | anything else (numbers, strings, whitespace) | nothing |
//!
//! Every decision is plain text plus [`SqlCompletion`] metadata - no window, no gpui -
//! so it unit-tests exactly like completion does.

use std::ops::Range;

use super::{Relation, SqlCompletion, data, scan_context, strip_quotes};

/// One hover hint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverInfo {
  /// Markdown body, rendered by `HoverPopover` as-is.
  pub markdown: String,
  /// Source range (byte offsets) the hint describes; the editor underlines it.
  pub range: Range<usize>,
  /// Kind of the matched object: for test assertions and future per-kind icons.
  pub kind: HoverKind,
}

/// Kind of the described object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoverKind {
  Column,
  Table,
  Function,
  Keyword,
}

impl SqlCompletion {
  /// Compute the hover hint at the caret. `None` when there is nothing to show.
  pub fn hover(&self, sql: &str, offset: usize) -> Option<HoverInfo> {
    let ident = ident_at(sql, offset)?;
    let word = sql[ident.range.clone()].to_string();

    // Columns first: in `select u.|` the word is not a table name but it is a column.
    if let Some(info) = self.column_hover(sql, offset, &ident, &word) {
      return Some(info);
    }
    if let Some(info) = self.table_hover(&ident, &word) {
      return Some(info);
    }
    if let Some(info) = function_hover(&ident, &word) {
      return Some(info);
    }
    keyword_hover(&ident, &word)
  }

  fn column_hover(&self, sql: &str, offset: usize, ident: &Ident, word: &str) -> Option<HoverInfo> {
    // Reuse completion's context scan to learn which tables the statement mentions, then filter by qualifier.
    let scan = scan_context(sql, offset);
    let candidates: Vec<&Relation> = match ident.qualifier.as_deref() {
      Some(qualifier) => scan
        .relations
        .iter()
        .filter(|relation| {
          relation.alias.as_deref() == Some(qualifier) || relation.name.ends_with(qualifier)
        })
        .collect(),
      None => scan.relations.iter().collect(),
    };

    // No `from` / `join` yet (e.g. before `from` in `select id from`): fall back to every
    // column of the default db, mirroring completion's degradation rule.
    let mut owners: Vec<(String, String)> = Vec::new();
    for relation in &candidates {
      for (table, columns) in self.tables_named(&relation.name) {
        if columns
          .iter()
          .any(|(name, _)| name.eq_ignore_ascii_case(word))
        {
          owners.push((table, relation.name.clone()));
        }
      }
    }
    if owners.is_empty()
      && ident.qualifier.is_none()
      && let Some(default) = self.default_database.as_deref()
      && let Some(tables) = self.tables.get(default)
    {
      for (table, columns) in tables {
        if columns
          .iter()
          .any(|(name, _)| name.eq_ignore_ascii_case(word))
        {
          owners.push((table.clone(), table.clone()));
        }
      }
    }

    let (table, dtype) = owners.first().and_then(|(table, _)| {
      self
        .tables
        .values()
        .find_map(|tables| tables.get(table))
        .and_then(|columns| {
          columns
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(word))
            .map(|(_, dtype)| (table.clone(), dtype.clone()))
        })
    })?;

    let mut md = format!("**{}**  `{}`\n\n", word, dtype);
    md.push_str(&format!("列 · 表 `{}`", table));
    if owners.len() > 1 {
      md.push_str(&format!("（另有 {} 张表含同名列）", owners.len() - 1));
    }
    Some(HoverInfo {
      markdown: md,
      range: ident.range.clone(),
      kind: HoverKind::Column,
    })
  }

  /// `name` may be `schema.table` or a bare table name.
  fn tables_named(&self, name: &str) -> Vec<(String, Vec<(String, String)>)> {
    let (db_hint, table) = match name.rsplit_once('.') {
      Some((db, table)) => (Some(db), table),
      None => (None, name),
    };
    let table = strip_quotes(table);

    let mut out = Vec::new();
    for (db, tables) in &self.tables {
      if let Some(hint) = db_hint
        && !db.eq_ignore_ascii_case(hint)
      {
        continue;
      }
      if let Some(columns) = tables.get(table) {
        out.push((table.to_string(), columns.clone()));
      }
    }
    out
  }

  fn table_hover(&self, ident: &Ident, word: &str) -> Option<HoverInfo> {
    let table = strip_quotes(word);
    for (db, tables) in &self.tables {
      if let Some(columns) = tables.get(table) {
        let mut md = format!("**{}**\n\n表 ·", table);
        md.push_str(if db.is_empty() { " 默认库" } else { " 库" });
        md.push_str(&format!(" `{}` · {} 列\n\n", db, columns.len()));
        for (name, dtype) in columns.iter().take(12) {
          md.push_str(&format!("- `{}` {}\n", name, dtype));
        }
        if columns.len() > 12 {
          md.push_str(&format!("- …另有 {} 列\n", columns.len() - 12));
        }
        return Some(HoverInfo {
          markdown: md,
          range: ident.range.clone(),
          kind: HoverKind::Table,
        });
      }
    }
    None
  }
}

fn function_hover(ident: &Ident, word: &str) -> Option<HoverInfo> {
  let upper = word.to_uppercase();
  data::FUNCTIONS
    .iter()
    .find(|name| name.eq_ignore_ascii_case(&upper))
    .map(|name| HoverInfo {
      markdown: format!("**{name}**\n\nDuckDB 内置函数"),
      range: ident.range.clone(),
      kind: HoverKind::Function,
    })
}

fn keyword_hover(ident: &Ident, word: &str) -> Option<HoverInfo> {
  data::KEYWORDS
    .iter()
    .find(|keyword| keyword.eq_ignore_ascii_case(word))
    .map(|keyword| HoverInfo {
      markdown: format!("**{keyword}**\n\nSQL 关键字"),
      range: ident.range.clone(),
      kind: HoverKind::Keyword,
    })
}

/// The identifier at the caret, plus the `x` of a preceding `x.`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ident {
  range: Range<usize>,
  qualifier: Option<String>,
}

/// Identifier at `offset`.
///
/// Two edge cases:
///
/// 1. the caret sits at the **end** of an identifier (common when the mouse sweeps over
///    `users`) - `sql[offset..]` is whitespace, so snapping left is required;
/// 2. the offset lands inside a multi-byte character - clamp to a char boundary, never panic.
fn ident_at(sql: &str, offset: usize) -> Option<Ident> {
  let offset = clamp_to_char_boundary(sql, offset);

  let mut start = offset;
  for (index, ch) in sql[..offset].char_indices().rev() {
    if is_ident_char(ch) {
      start = index;
    } else {
      break;
    }
  }

  let mut end = offset;
  for (index, ch) in sql[offset..].char_indices() {
    if is_ident_char(ch) {
      end = offset + index + ch.len_utf8();
    } else {
      break;
    }
  }

  if start == end {
    return None;
  }

  // Qualifier: the `u` before `email` in `u.email`.
  let qualifier = sql[..start]
    .strip_suffix('.')
    .and_then(|head| {
      let head = head.trim_end_matches(is_ident_char);
      let name_end = head.len();
      let name_start = head
        .char_indices()
        .rev()
        .take_while(|(_, ch)| is_ident_char(*ch))
        .map(|(index, _)| index)
        .last()
        .unwrap_or(name_end);
      (name_start < name_end).then(|| strip_quotes(&head[name_start..name_end]).to_string())
    })
    .filter(|qualifier| !qualifier.is_empty());

  Some(Ident {
    range: start..end,
    qualifier,
  })
}

fn is_ident_char(ch: char) -> bool {
  ch.is_alphanumeric() || ch == '_' || ch == '$'
}

fn clamp_to_char_boundary(text: &str, offset: usize) -> usize {
  let mut offset = offset.min(text.len());
  while offset > 0 && !text.is_char_boundary(offset) {
    offset -= 1;
  }
  offset
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::collections::BTreeMap;

  fn meta() -> SqlCompletion {
    let mut main = BTreeMap::new();
    main.insert(
      "users".to_string(),
      vec![
        ("id".to_string(), "INTEGER".to_string()),
        ("email".to_string(), "VARCHAR".to_string()),
      ],
    );
    main.insert(
      "orders".to_string(),
      vec![("total".to_string(), "DECIMAL(10,2)".to_string())],
    );
    let mut tables = BTreeMap::new();
    tables.insert("main".to_string(), main);
    SqlCompletion::new(tables).with_default_database("main")
  }

  /// `|` marks the caret position.
  fn hover_at(sql: &str) -> Option<HoverInfo> {
    let offset = sql.find('|').expect("marker");
    let sql = sql.replace('|', "");
    meta().hover(&sql, offset)
  }

  #[test]
  fn hover_on_column_reports_type_and_table() {
    let info = hover_at("select u.email| from users u").expect("column hover");
    assert_eq!(info.kind, HoverKind::Column);
    assert!(info.markdown.contains("VARCHAR"), "{}", info.markdown);
    assert!(info.markdown.contains("users"), "{}", info.markdown);
  }

  #[test]
  fn hover_finds_column_in_unqualified_position() {
    let info = hover_at("select id, email from users where |email is not null")
      .expect("column hover in where");
    assert_eq!(info.kind, HoverKind::Column);
    assert!(info.markdown.contains("VARCHAR"));
  }

  #[test]
  fn hover_on_table_lists_columns() {
    let info = hover_at("select * from users|").expect("table hover");
    assert_eq!(info.kind, HoverKind::Table);
    assert!(info.markdown.contains("2 列"), "{}", info.markdown);
    assert!(info.markdown.contains("email"));
  }

  #[test]
  fn hover_on_function_and_keyword() {
    let info = hover_at("select count|(*) from users").expect("function hover");
    assert_eq!(info.kind, HoverKind::Function);

    let info = hover_at("|select 1").expect("keyword hover");
    assert_eq!(info.kind, HoverKind::Keyword);
    assert!(info.markdown.contains("SELECT"));
  }

  #[test]
  fn hover_returns_none_on_punctuation_and_literals() {
    assert!(hover_at("select 1,| 2").is_none());
    assert!(hover_at("select 'abc' |, 1").is_none());
    // Whitespace between two words: match the editor's own `word_range` and do not snap to the
    // previous word, or the hint body and the underline would disagree.
    assert!(hover_at("select * from users | where 1=1").is_none());
  }

  #[test]
  fn hover_range_covers_only_the_identifier() {
    let info = hover_at("select u.email| from users u").expect("column hover");
    let sql = "select u.email from users u";
    assert_eq!(&sql[info.range.clone()], "email");
  }

  #[test]
  fn hover_survives_multibyte_and_offset_past_end() {
    // Clamp an offset sitting inside a multi-byte character; never panic.
    let sql = "-- 查询\nselect 1";
    let completion = meta();
    assert!(completion.hover(sql, 2).is_none());
    assert!(completion.hover(sql, sql.len() + 100).is_none());
  }

  #[test]
  fn ident_at_works_at_word_end_and_rejects_surrounding_space() {
    let sql = "select * from users ";
    // Exactly at the end of an identifier (next char is whitespace): still a hit.
    let ident = ident_at(sql, 19).expect("offset at word end should still attach");
    assert_eq!(&sql[ident.range], "users");
    // In the middle of whitespace: no identifier, same as the editor's `word_range`.
    assert!(ident_at(sql, 20).is_none());
    // In the middle of a word: hit.
    let ident = ident_at(sql, 16).expect("offset inside word");
    assert_eq!(&sql[ident.range], "users");
  }
}
