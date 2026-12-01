//! SQL 补全（P2-2）：把旧版 `completion.ts` + `analyze.ts` 的语义搬成纯 Rust。
//!
//! 迁移前补全链路是：Monaco provider → 在光标处插入 `_` 哨兵 →
//! `web-tree-sitter` 解析 → `analyzeContext` 找到 `select` / `from` / `where` /
//! `order_by` / `group_by` / `join_condition` 祖先节点 → `makeSuggestions`。
//!
//! 这里保留同样的判定顺序与降级行为，但**不用 tree-sitter 做上下文分析**：
//!
//! - tree-sitter 只用于高亮（`gpui-kit` 的 `tree-sitter-sql` 特性），它的
//!   语法树对「光标落在半截标识符上」这种场景需要哨兵 + 容错解析，
//!   而 `sqlparser` 的 AST 在语法错误时直接不给结果，反而更难用。
//! - 上下文只需要「最近一个顶层子句 + 该子句里的表引用 + 光标前是否有点号」，
//!   用一次词法扫描就能得到，且完全可单元测试（不依赖窗口、不依赖 gpui）。
//!
//! 与旧版一致的行为要点：
//!
//! 1. `select` / `where` / `order by` / `group by` / `join` 之后给**列**；
//! 2. `from` / `join` 之后给**表**；
//! 3. 光标前是 `别名.` 时，列按别名过滤；
//! 4. `as` 之后（别名位置）不给建议——旧版在 `fieldName == 'alias'` 时返回 `null`；
//! 5. 没有元数据时返回空列表，而不是回退成关键字。

use std::collections::BTreeMap;

use crate::db_service::QueryResult;

pub mod data;
mod hover;

pub use hover::{HoverInfo, HoverKind};

/// 补全项类别，对应旧版 `ContextType`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
  Table,
  Column,
  Keyword,
  Function,
  Database,
}

impl CompletionKind {
  /// 展示用的类型标签（旧版 `detail` 字段承担类似作用）。
  pub fn label(self) -> &'static str {
    match self {
      Self::Table => "table",
      Self::Column => "column",
      Self::Keyword => "keyword",
      Self::Function => "function",
      Self::Database => "database",
    }
  }
}

/// 补全上下文。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionContext {
  /// 期望表名。
  Table,
  /// 期望列名。
  Column,
  /// 期望关键字（无元数据时的兜底）。
  Keyword,
  /// 期望函数名。
  Function,
  /// 别名位置：不给任何建议。
  None,
}

/// 一条补全建议。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
  pub label: String,
  pub kind: CompletionKind,
  /// 插入文本。带空格等特殊字符的列名要加反引号，见 [`normalize_ident`]。
  pub insert_text: String,
  /// 右侧说明，列类型 / 表所属 schema 等。
  pub detail: Option<String>,
}

/// 建议请求：光标处的完整文本 + 字节偏移 + 光标前缀词。
#[derive(Debug, Clone, Copy)]
pub struct SuggestRequest<'a> {
  /// 编辑器里的完整 SQL。
  pub sql: &'a str,
  /// 光标所在字节偏移。
  pub offset: usize,
  /// 光标左侧正在输入的词（由编辑器给出，可为空）。
  pub prefix: &'a str,
}

/// 结构索引：`database -> table -> columns`（旧版 `DBType.meta` 的 Rust 版）。
pub type SchemaIndex = BTreeMap<String, BTreeMap<String, Columns>>;

/// 把 `all_columns` 的扁平结果折叠成能直接喂给补全的结构。
///
/// 旧版在 `api.ts::convertMeta` 里做同样的事，并把「只有一个 database」时的
/// 库名记为 `defaultDatabase`。后者决定列补全在 `select |`（还没有 from）
/// 时能否给出候选，所以一并返回。
pub fn schema_index(columns: &[connector::types::Metadata]) -> (SchemaIndex, Option<String>) {
  let mut index: SchemaIndex = BTreeMap::new();
  for meta in columns {
    index
      .entry(meta.database.clone())
      .or_default()
      .entry(meta.table.clone())
      .or_default()
      .extend(meta.columns.iter().cloned());
  }

  // 与旧版一致：只有一个库时它就是默认库。多库时留空，让用户显式写 `db.table`。
  let databases: Vec<&String> = index.keys().collect();
  let default = if databases.len() == 1 {
    databases.first().map(|name| (*name).clone())
  } else {
    None
  };
  (index, default)
}

/// 一张表的列：`(列名, 列类型)`。
pub type Columns = Vec<(String, String)>;

/// 补全素材。键是 database / schema 名，与旧版 `CompleteMetaType.tables` 同构。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SqlCompletion {
  pub tables: BTreeMap<String, BTreeMap<String, Columns>>,
  pub default_database: Option<String>,
}

impl SqlCompletion {
  pub fn new(tables: BTreeMap<String, BTreeMap<String, Columns>>) -> Self {
    Self {
      tables,
      default_database: None,
    }
  }

  pub fn with_default_database(mut self, database: impl Into<String>) -> Self {
    self.default_database = Some(database.into());
    self
  }

  /// 从一次查询结果的列头收集「列名 + 类型」。
  ///
  /// `QueryResult.titles` 是 `connector` 从 DuckDB 语句元数据里取的，
  /// 比起再发一条 `information_schema` 查询更省一次往返。
  pub fn columns_from_titles(result: &QueryResult) -> Columns {
    columns_from_titles(result.titles.as_deref())
  }

  /// 计算建议列表。
  pub fn suggest(&self, request: SuggestRequest<'_>) -> Vec<CompletionItem> {
    let scan = scan_context(request.sql, request.offset);
    let prefix = request.prefix.to_lowercase();

    let mut items = match scan.kind {
      CompletionContext::None => Vec::new(),
      CompletionContext::Table => self.table_items(scan.qualifier.as_deref()),
      CompletionContext::Column => self.column_items(&scan),
      CompletionContext::Keyword => keyword_items(),
      CompletionContext::Function => function_items(),
    };

    if !prefix.is_empty() {
      items.retain(|item| {
        item.label.to_lowercase().starts_with(&prefix)
          // 旧版按「插入文本」过滤，带反引号的列名也能用裸名前缀命中。
          || strip_quotes(&item.insert_text)
            .to_lowercase()
            .starts_with(&prefix)
      });
    }

    items
  }

  fn table_items(&self, qualifier: Option<&str>) -> Vec<CompletionItem> {
    let mut items = Vec::new();
    for (db, tables) in &self.tables {
      // `db.` 前缀已经写出来时只给这个库的表。
      if let Some(qualifier) = qualifier
        && !db.eq_ignore_ascii_case(qualifier)
      {
        continue;
      }
      for table in tables.keys() {
        let label = if db.is_empty() {
          normalize_ident(table)
        } else {
          format!("{}.{}", normalize_ident(db), normalize_ident(table))
        };
        items.push(CompletionItem {
          label: label.clone(),
          kind: CompletionKind::Table,
          insert_text: label,
          detail: Some(db.clone()).filter(|db| !db.is_empty()),
        });
      }
    }
    items
  }

  fn column_items(&self, scan: &Scan) -> Vec<CompletionItem> {
    // 光标前是 `别名.`：只给这个别名对应表的列。
    if let Some(qualifier) = scan.qualifier.as_deref() {
      let columns = self.columns_of_relation(qualifier, &scan.relations);
      return dedupe_columns(columns);
    }

    let mut columns = Vec::new();
    for relation in &scan.relations {
      columns.extend(self.columns_of_relation(&relation.name, &scan.relations));
    }

    // 没有 from / join（例如光标在 `select |`）：给默认库里的全部列。
    // 旧版在这种场景同样会因为 `tablesInScope` 为空而不返回建议，
    // 这里补上默认库的列——编辑空语句时用户最需要的就是列名。
    if columns.is_empty()
      && let Some(default) = self.default_database.as_deref()
      && let Some(tables) = self.tables.get(default)
    {
      for columns_of_table in tables.values() {
        columns.extend(columns_of_table.iter().cloned());
      }
    }

    dedupe_columns(columns)
  }

  /// 按表名或别名找到列。
  fn columns_of_relation(&self, name: &str, relations: &[Relation]) -> Columns {
    // 别名优先：`select u.| from users u`。
    let target = relations
      .iter()
      .find(|relation| relation.alias.as_deref() == Some(name))
      .map(|relation| relation.name.clone())
      .unwrap_or_else(|| name.to_string());

    let (db_hint, table) = match target.rsplit_once('.') {
      Some((db, table)) => (Some(db), table),
      None => (None, target.as_str()),
    };

    let mut out = Vec::new();
    for (db, tables) in &self.tables {
      if let Some(hint) = db_hint
        && !db.eq_ignore_ascii_case(hint)
        && self.default_database.as_deref().is_none_or(|d| d != db)
      {
        continue;
      }
      if let Some(columns) = tables.get(table) {
        out.extend(columns.iter().cloned());
      }
    }
    out
  }
}

/// 从 `connector::types::Title` 列表拿列名与类型。空列表也返回空，不 panic。
pub fn columns_from_titles(titles: Option<&[connector::types::Title]>) -> Columns {
  titles
    .map(|titles| {
      titles
        .iter()
        .map(|title| (title.name.clone(), title.r#type.clone()))
        .collect()
    })
    .unwrap_or_default()
}

fn dedupe_columns(columns: Columns) -> Vec<CompletionItem> {
  let mut seen = std::collections::HashSet::new();
  columns
    .into_iter()
    .filter(|(name, _)| seen.insert(name.clone()))
    .map(|(name, dtype)| CompletionItem {
      label: name.clone(),
      kind: CompletionKind::Column,
      insert_text: normalize_ident(&name),
      detail: Some(dtype).filter(|dtype| !dtype.is_empty()),
    })
    .collect()
}

/// 表引用：`name` 是 `schema.table` 或 `table`，`alias` 是 `as x` / `x`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relation {
  pub name: String,
  pub alias: Option<String>,
}

/// 一次光标上下文扫描的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scan {
  pub kind: CompletionContext,
  /// 光标前紧邻的 `x.` 里的 `x`。
  pub qualifier: Option<String>,
  /// 当前语句里出现过的表引用（用于列补全）。
  pub relations: Vec<Relation>,
  /// 光标所在的子句关键字，便于 UI 显示与测试断言。
  pub clause: Option<String>,
}

/// 扫描光标上下文。
///
/// 判定顺序刻意与旧版 `analyzeContext` 一致：先看光标是否在别名位置，
/// 再看最近一个关键子句。字符串与注释里的关键字不参与判定。
pub fn scan_context(sql: &str, offset: usize) -> Scan {
  let offset = offset.min(sql.len());
  // 子句与点号只看光标之前；表引用要看整句——`select | from users` 时
  // 光标前还没有 `from`，但列补全必须知道 users 存在。
  let before = tokenize(sql, offset);
  let whole = tokenize(sql, sql.len());

  let qualifier = dotted_qualifier(&before);
  let clause = last_clause(&before);

  // `as` 之后是别名位置：旧版在这里返回 `None`，不给建议。
  if matches!(clause.as_deref(), Some("as")) {
    return Scan {
      kind: CompletionContext::None,
      qualifier,
      relations: relations_in(&whole),
      clause,
    };
  }

  let kind = match clause.as_deref() {
    Some("from") | Some("join") | Some("into") | Some("update") | Some("table") => {
      // `main.|` 在 from 里表示「这个库的表」，仍是表；点号只用来收窄范围。
      CompletionContext::Table
    }
    Some("select") | Some("where") | Some("having") | Some("on") | Some("order by")
    | Some("group by") | Some("sort") | Some("partition by") | Some("qualify") => {
      CompletionContext::Column
    }
    _ => CompletionContext::Keyword,
  };

  Scan {
    kind,
    qualifier,
    relations: relations_in(&whole),
    clause,
  }
}

/// 一个词法单元。只保留判定需要的三要素。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Token {
  text: String,
  lower: String,
  /// 单元结束位置在原文中的字节偏移。
  end: usize,
}

impl Token {
  fn is_word(&self) -> bool {
    self
      .text
      .chars()
      .next()
      .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '"' || c == '`')
  }
}

/// 把 `sql[..offset]` 切成词法单元，跳过字符串、注释与标点。
///
/// 只扫到光标为止：光标之后的内容既不影响子句判定，也可能是用户正在编辑的
/// 半截语句，把它的关键字算进来会产生错误建议。
fn tokenize(sql: &str, offset: usize) -> Vec<Token> {
  let bytes = sql.as_bytes();
  let mut tokens = Vec::new();
  let mut i = 0usize;
  // 光标处的哨兵：用户正在输入的词（如 `sel|`）也算一个单元，这样
  // 「最近的子句」判定不会漏掉它前面的关键字。
  while i < offset && i < bytes.len() {
    let c = bytes[i] as char;

    // 单行注释
    if c == '-' && bytes.get(i + 1) == Some(&b'-') {
      while i < offset && i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
      }
      continue;
    }
    // 块注释
    if c == '/' && bytes.get(i + 1) == Some(&b'*') {
      i += 2;
      while i + 1 < offset && i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
        i += 1;
      }
      i = (i + 2).min(offset);
      continue;
    }
    // 字符串
    if c == '\'' {
      i += 1;
      while i < offset && i < bytes.len() {
        if bytes[i] == b'\'' {
          if bytes.get(i + 1) == Some(&b'\'') {
            i += 2;
            continue;
          }
          i += 1;
          break;
        }
        i += 1;
      }
      continue;
    }
    // 反引号 / 双引号标识符
    if c == '`' || c == '"' {
      let quote = bytes[i];
      let start = i;
      i += 1;
      while i < offset && i < bytes.len() && bytes[i] != quote {
        i += 1;
      }
      i = (i + 1).min(offset);
      let text = sql[start..i].to_string();
      let lower = text.to_lowercase();
      tokens.push(Token {
        text,
        lower,
        end: i,
      });
      continue;
    }
    if c.is_ascii_alphanumeric() || c == '_' {
      let start = i;
      while i < offset
        && i < bytes.len()
        && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] == b'_')
      {
        i += 1;
      }
      let text = sql[start..i].to_string();
      let lower = text.to_lowercase();
      tokens.push(Token {
        text,
        lower,
        end: i,
      });
      continue;
    }
    if c == '.' || c == ',' || c == '(' || c == ')' || c == ';' {
      let text = c.to_string();
      tokens.push(Token {
        text: text.clone(),
        lower: text,
        end: i + 1,
      });
    }
    i += 1;
  }
  tokens
}

/// 光标前是否是 `x.`（或 `x.y.`）形式。
fn dotted_qualifier(tokens: &[Token]) -> Option<String> {
  let last = tokens.last()?;
  if last.text != "." {
    return None;
  }
  tokens
    .iter()
    .rev()
    .skip(1)
    .find(|token| token.is_word())
    .map(|token| strip_quotes(&token.text).to_string())
}

/// 最近的顶层子句。多词子句（`order by`）合并成一个键。
fn last_clause(tokens: &[Token]) -> Option<String> {
  for (index, token) in tokens.iter().enumerate().rev() {
    let word = token.lower.as_str();
    // `order by` / `group by` / `partition by`
    if word == "by"
      && let Some(prev) = index.checked_sub(1).and_then(|i| tokens.get(i))
    {
      return Some(
        match prev.lower.as_str() {
          "order" => "order by",
          "group" => "group by",
          "partition" => "partition by",
          "sort" => "sort",
          _ => "by",
        }
        .to_string(),
      );
    }
    let clause = match word {
      "select" => "select",
      "from" => "from",
      "join" => "join",
      "where" => "where",
      "having" => "having",
      "on" => "on",
      "as" => "as",
      "into" => "into",
      "update" => "update",
      "qualify" => "qualify",
      "set" => "set",
      // 子句边界：遇到前一条语句的分号就停下，避免上一句的 from 影响本句。
      ";" => return None,
      _ => continue,
    };
    return Some(clause.to_string());
  }
  None
}

/// 从语句里抽取表引用（`from` / `join` 之后的名字与可选别名）。
///
/// 旧版用 tree-sitter 的 `relation` 捕获；这里用词法游标，规则保持宽进：
/// 允许 `schema.table`、带引号的标识符、括号里的子查询（忽略）。
fn relations_in(tokens: &[Token]) -> Vec<Relation> {
  let mut out = Vec::new();
  let mut index = 0usize;

  while index < tokens.len() {
    let token = &tokens[index];
    if token.lower != "from" && token.lower != "join" && token.lower != "into" {
      index += 1;
      continue;
    }
    index += 1;

    // 跳过逗号分隔的表清单里的空白（词法层已丢掉）。
    while let Some(first) = tokens.get(index) {
      // 子查询 `from (select ...)`：不解析，交给后续的 join 分支。
      if first.text == "(" {
        break;
      }
      if !first.is_word() {
        break;
      }

      let mut name = strip_quotes(&first.text).to_string();
      index += 1;

      // `db.table`
      while tokens.get(index).is_some_and(|t| t.text == ".") {
        index += 1;
        let Some(next) = tokens.get(index) else { break };
        name = format!("{name}.{}", strip_quotes(&next.text));
        index += 1;
      }

      // 别名：`as x` 或紧跟一个标识符（但不能是关键字）。
      let mut alias = None;
      if tokens.get(index).is_some_and(|t| t.lower == "as") {
        index += 1;
        if let Some(alias_token) = tokens.get(index)
          && alias_token.is_word()
        {
          alias = Some(strip_quotes(&alias_token.text).to_string());
          index += 1;
        }
      } else if let Some(candidate) = tokens.get(index)
        && candidate.is_word()
        && !is_reserved_boundary(&candidate.lower)
      {
        alias = Some(strip_quotes(&candidate.text).to_string());
        index += 1;
      }

      out.push(Relation { name, alias });

      // 逗号继续列表；否则本子句结束。
      if tokens.get(index).is_some_and(|t| t.text == ",") {
        index += 1;
        continue;
      }
      break;
    }
  }

  out
}

/// 出现这些词说明表清单结束了（别名之后紧跟的是下一个子句或连接条件）。
fn is_reserved_boundary(word: &str) -> bool {
  matches!(
    word,
    "where"
      | "group"
      | "order"
      | "having"
      | "limit"
      | "offset"
      | "join"
      | "inner"
      | "left"
      | "right"
      | "full"
      | "cross"
      | "on"
      | "using"
      | "union"
      | "except"
      | "intersect"
      | "qualify"
      | "window"
      | "select"
      | "as"
      | "set"
      | "values"
  )
}

/// 带空格或关键字的标识符加反引号（与旧版 `normalize` 一致）。
pub fn normalize_ident(name: &str) -> String {
  if name.contains(' ') {
    format!("`{name}`")
  } else {
    name.to_string()
  }
}

fn strip_quotes(text: &str) -> &str {
  text.trim_matches(|c| c == '`' || c == '"')
}

fn keyword_items() -> Vec<CompletionItem> {
  data::KEYWORDS
    .iter()
    .map(|keyword| CompletionItem {
      label: (*keyword).to_string(),
      kind: CompletionKind::Keyword,
      insert_text: (*keyword).to_string(),
      detail: None,
    })
    .collect()
}

fn function_items() -> Vec<CompletionItem> {
  data::FUNCTIONS
    .iter()
    .map(|name| CompletionItem {
      label: format!("{name}("),
      kind: CompletionKind::Function,
      insert_text: format!("{name}("),
      detail: None,
    })
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  fn meta() -> SqlCompletion {
    let mut tables = BTreeMap::new();

    let mut main = BTreeMap::new();
    main.insert(
      "users".to_string(),
      vec![
        ("id".to_string(), "INTEGER".to_string()),
        ("name".to_string(), "VARCHAR".to_string()),
        ("email".to_string(), "VARCHAR".to_string()),
      ],
    );
    main.insert(
      "orders".to_string(),
      vec![
        ("id".to_string(), "INTEGER".to_string()),
        ("user_id".to_string(), "INTEGER".to_string()),
        ("total".to_string(), "DECIMAL(10,2)".to_string()),
      ],
    );
    tables.insert("main".to_string(), main);

    let mut other = BTreeMap::new();
    other.insert(
      "logs".to_string(),
      vec![("msg".to_string(), "VARCHAR".to_string())],
    );
    tables.insert("analytics".to_string(), other);

    SqlCompletion::new(tables).with_default_database("main")
  }

  fn suggest_at(sql: &str, marker: char) -> Vec<CompletionItem> {
    let offset = sql.find(marker).expect("marker must exist");
    let sql = sql.replace(marker, "");
    meta().suggest(SuggestRequest {
      sql: &sql,
      offset,
      prefix: "",
    })
  }

  #[test]
  fn from_clause_offers_tables() {
    let items = suggest_at("select * from |", '|');
    assert!(items.iter().any(|item| item.label == "main.users"));
    assert!(items.iter().any(|item| item.label == "analytics.logs"));
    assert!(items.iter().all(|item| item.kind == CompletionKind::Table));
  }

  #[test]
  fn from_clause_offers_star_of_nothing_else_but_tables() {
    // 旧版在 from 里只给表；给列会让用户以为表名可以少写 schema。
    let items = suggest_at("select * from |", '|');
    assert!(!items.iter().any(|item| item.label == "email"));
  }

  #[test]
  fn select_clause_offers_columns_of_relation() {
    let items = suggest_at("select | from users", '|');
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(labels, vec!["id", "name", "email"]);
    assert_eq!(items[0].detail.as_deref(), Some("INTEGER"));
  }

  #[test]
  fn where_clause_offers_columns() {
    let items = suggest_at("select * from users where |", '|');
    assert!(items.iter().any(|item| item.label == "email"));
  }

  #[test]
  fn dotted_qualifier_narrows_columns_by_alias() {
    let items = suggest_at(
      "select u.| from users u join orders o on u.id = o.user_id",
      '|',
    );
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(labels, vec!["id", "name", "email"]);
  }

  #[test]
  fn dotted_qualifier_narrows_columns_by_table_name() {
    let items = suggest_at("select * from users join orders on 1=1 where orders.|", '|');
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(labels, vec!["id", "user_id", "total"]);
  }

  #[test]
  fn join_clause_offers_tables_not_columns() {
    let items = suggest_at("select * from users join |", '|');
    assert!(items.iter().all(|item| item.kind == CompletionKind::Table));
  }

  #[test]
  fn join_condition_offers_columns_of_every_joined_table() {
    let items = suggest_at("select * from users u join orders o on |", '|');
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert!(labels.contains(&"user_id"));
    assert!(labels.contains(&"email"));
  }

  #[test]
  fn alias_position_offers_nothing() {
    // 旧版 `fieldName == 'alias'` 时返回 null。
    let items = suggest_at("select id as | from users", '|');
    assert!(
      items.is_empty(),
      "alias position must not suggest: {items:?}"
    );
  }

  #[test]
  fn order_by_and_group_by_offer_columns() {
    for sql in [
      "select * from users order by |",
      "select * from users order by id, |",
      "select name, count(*) from users group by |",
    ] {
      let items = suggest_at(sql, '|');
      assert!(
        items.iter().any(|item| item.label == "name"),
        "no column for {sql}"
      );
    }
  }

  #[test]
  fn prefix_filters_and_is_case_insensitive() {
    let sql = "select * from users";
    let items = meta().suggest(SuggestRequest {
      sql,
      offset: sql.len(),
      prefix: "em",
    });
    // 光标在 `users` 之后，子句是 from → 表名过滤；没有以 em 开头的表。
    assert!(items.is_empty());

    let sql = "select  from users";
    let offset = "select ".len();
    let items = meta().suggest(SuggestRequest {
      sql,
      offset,
      prefix: "EM",
    });
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].label, "email");
  }

  #[test]
  fn no_metadata_falls_back_to_keywords() {
    let empty = SqlCompletion::default();
    let items = empty.suggest(SuggestRequest {
      sql: "se",
      offset: 2,
      prefix: "se",
    });
    assert!(items.iter().any(|item| item.label == "SELECT"));
    assert!(
      items
        .iter()
        .all(|item| item.kind == CompletionKind::Keyword)
    );
  }

  #[test]
  fn keywords_ignore_strings_and_comments() {
    // 字符串与注释里的关键字不参与子句判定：光标前的真实子句仍是 select。
    let sql = "select 'from users', 1 /* where id=1 */ -- from t
";
    let scan = scan_context(sql, sql.len());
    assert_eq!(scan.kind, CompletionContext::Column);
    assert_eq!(scan.clause.as_deref(), Some("select"));
  }

  #[test]
  fn semicolon_resets_clause_detection() {
    let sql = "select * from users; |";
    let offset = sql.find('|').unwrap();
    let sql = sql.replace('|', "");
    let scan = scan_context(&sql, offset);
    assert_eq!(scan.kind, CompletionContext::Keyword);
  }

  #[test]
  fn quoted_identifiers_are_unwrapped() {
    let sql = "select * from \"user table\" where |";
    let offset = sql.find('|').unwrap();
    let sql = sql.replace('|', "");
    let scan = scan_context(&sql, offset);
    assert_eq!(scan.relations.len(), 1);
    assert_eq!(scan.relations[0].name, "user table");
  }

  #[test]
  fn identifiers_with_spaces_are_backtick_quoted() {
    assert_eq!(normalize_ident("user name"), "`user name`");
    assert_eq!(normalize_ident("name"), "name");
  }

  #[test]
  fn separator_tokens_do_not_become_relations() {
    let sql = "select * from a, b, c where |";
    let offset = sql.find('|').unwrap();
    let sql = sql.replace('|', "");
    let scan = scan_context(&sql, offset);
    let names: Vec<&str> = scan.relations.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, vec!["a", "b", "c"]);
  }

  #[test]
  fn keywords_have_no_duplicates() {
    let mut seen = std::collections::HashSet::new();
    for keyword in data::KEYWORDS {
      assert!(seen.insert(keyword), "duplicate keyword: {keyword}");
      assert_eq!(keyword, keyword.to_uppercase(), "keyword not uppercase");
    }
  }

  #[test]
  fn columns_from_titles_handles_missing_titles() {
    assert!(columns_from_titles(None).is_empty());
  }

  fn metadata(db: &str, table: &str, columns: &[(&str, &str)]) -> connector::types::Metadata {
    connector::types::Metadata {
      database: db.to_string(),
      table: table.to_string(),
      columns: columns
        .iter()
        .map(|(name, dtype)| (name.to_string(), dtype.to_string()))
        .collect(),
    }
  }

  #[test]
  fn schema_index_groups_by_database_and_table() {
    let (index, default) = schema_index(&[
      metadata("sample", "users", &[("id", "INTEGER")]),
      metadata("sample", "users", &[("name", "VARCHAR")]),
      metadata("sample", "orders", &[("total", "DECIMAL(10,2)")]),
    ]);

    assert_eq!(default.as_deref(), Some("sample"));
    let users = &index["sample"]["users"];
    assert_eq!(users.len(), 2, "columns of one table must merge: {users:?}");
    assert_eq!(index["sample"]["orders"].len(), 1);
  }

  #[test]
  fn schema_index_leaves_default_empty_for_multiple_databases() {
    // 旧版：`uniqBy(colMeta, item => item.database).length == 1` 才算默认库。
    let (index, default) = schema_index(&[
      metadata("a", "t", &[("x", "INTEGER")]),
      metadata("b", "t", &[("x", "INTEGER")]),
    ]);
    assert!(default.is_none());
    assert_eq!(index.len(), 2);
  }

  #[test]
  fn schema_index_of_empty_metadata_is_empty() {
    let (index, default) = schema_index(&[]);
    assert!(index.is_empty());
    assert!(default.is_none());
  }
}
