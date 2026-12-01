//! SQL 悬停提示（P2-6 补充项），替代 Monaco 内建的 hover。
//!
//! 迁移方案 §5.6 把「悬停提示」标为「需自建」：Monaco 自带一套类型/关键字
//! 文档，Kit 的编辑器只提供 `HoverProvider` 接口（见
//! `gpui-base::input::editor::lsp::hover`），内容要自己给。
//!
//! 这里**不引入 LSP 服务端**，而是复用补全已经握在手里的两份数据：
//!
//! | 光标处 | 提示内容 |
//! | --- | --- |
//! | `users` / `main.users` | 表的所属库、列清单 |
//! | `select u.email` 里的 `email` | 列类型、所属表 |
//! | `count(` | 函数名（DuckDB 内置） |
//! | `select` | 关键字 |
//! | 其他（数字、字符串、空白） | 不给提示 |
//!
//! 判定全部基于纯文本与 [`SqlCompletion`] 的元数据，不依赖窗口与 gpui，
//! 因此可以像补全一样写成单元测试。

use std::ops::Range;

use super::{Relation, SqlCompletion, data, scan_context, strip_quotes};

/// 一条悬停提示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverInfo {
  /// Markdown 正文，由 `HoverPopover` 直接渲染。
  pub markdown: String,
  /// 该提示对应的源码区间（字节偏移），编辑器用它给符号加下划线。
  pub range: Range<usize>,
  /// 命中的对象类别，便于测试断言，也方便以后按类别加图标。
  pub kind: HoverKind,
}

/// 提示对象的类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoverKind {
  Column,
  Table,
  Function,
  Keyword,
}

impl SqlCompletion {
  /// 计算光标处的悬停提示。没有可展示的信息时返回 `None`。
  pub fn hover(&self, sql: &str, offset: usize) -> Option<HoverInfo> {
    let ident = ident_at(sql, offset)?;
    let word = sql[ident.range.clone()].to_string();

    // 列优先：`select u.|` 这类写法里，词本身不是表名，但确实是列名。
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
    // 用补全的上下文扫描拿到「当前语句里出现过哪些表」，再按限定符过滤。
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

    // 没有 from / join 时（例如 `select id from` 之前）退回默认库的全部列，
    // 与补全的降级规则一致。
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

  /// `name` 可能是 `schema.table`，也可能是裸表名。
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

/// 光标所在标识符，以及它前面 `x.` 里的 `x`。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ident {
  range: Range<usize>,
  qualifier: Option<String>,
}

/// 取 `offset` 处的标识符。
///
/// 两个边界情况：
///
/// 1. 光标停在标识符的**末尾**（鼠标划过 `users` 时常见）——此时
///    `sql[offset..]` 是空白，必须允许「向左吸附」。
/// 2. 偏移落在多字节字符中间——先夹到字符边界，不能 `panic`。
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

  // 限定符：`u.email` 里 `email` 前面的 `u`。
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

  /// `|` 标记光标位置。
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
    // 落在两个词之间的空白上：与编辑器自己的 `word_range` 一致，不吸附到
    // 前一个词，避免提示内容与下划线范围对不上。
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
    // 中文注释：偏移落在多字节字符中间时夹到边界，不 panic。
    let sql = "-- 查询\nselect 1";
    let completion = meta();
    assert!(completion.hover(sql, 2).is_none());
    assert!(completion.hover(sql, sql.len() + 100).is_none());
  }

  #[test]
  fn ident_at_works_at_word_end_and_rejects_surrounding_space() {
    let sql = "select * from users ";
    // 正好停在标识符末尾（下一个字符是空白）：仍然命中该词。
    let ident = ident_at(sql, 19).expect("offset at word end should still attach");
    assert_eq!(&sql[ident.range], "users");
    // 停在空白中间：与编辑器自己的 `word_range` 一致，不给标识符。
    assert!(ident_at(sql, 20).is_none());
    // 在词的中间命中。
    let ident = ident_at(sql, 16).expect("offset inside word");
    assert_eq!(&sql[ident.range], "users");
  }
}
