//! SQL completion (P2-2): the semantics of `completion.ts` + `analyze.ts` as pure Rust.
//!
//! The old pipeline was: Monaco provider -> insert a `_` sentinel at the caret ->
//! `web-tree-sitter` parse -> `analyzeContext` finds the `select` / `from` / `where` /
//! `order_by` / `group_by` / `join_condition` ancestor -> `makeSuggestions`.
//!
//! The same decision order and fallbacks are kept, but **no tree-sitter context analysis**:
//!
//! - tree-sitter only highlights here (`gpui-kit`'s `tree-sitter-sql` feature). Its tree
//!   needs a sentinel and error-tolerant parsing when the caret sits on half an identifier,
//!   while `sqlparser` simply returns nothing on syntax errors - worse for this job.
//! - The context only needs "nearest top-level clause + its table refs + is there a dot
//!   before the caret", which one lexical scan yields and which unit-tests without gpui.
//!
//! Behaviour kept from the old version:
//!
//! 1. columns after `select` / `where` / `order by` / `group by` / `join`;
//! 2. tables after `from` / `join`;
//! 3. `alias.` before the caret filters columns by that alias;
//! 4. nothing after `as` (the old version returned `null` when `fieldName == 'alias'`);
//! 5. no metadata means an empty list, not a fallback to keywords.

use std::collections::BTreeMap;

use crate::db_service::QueryResult;

pub mod data;

/// Suggestion category, mirroring the old `ContextType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
  Table,
  Column,
  Keyword,
  Function,
  Database,
  /// Full path of a csv / parquet / xlsx file (non-duckdb sources).
  File,
}

impl CompletionKind {
  /// Type label for display (the old `detail` field played this role).
  pub fn label(self) -> &'static str {
    match self {
      Self::Table => "table",
      Self::Column => "column",
      Self::Keyword => "keyword",
      Self::Function => "function",
      Self::Database => "database",
      Self::File => "file",
    }
  }
}

/// Completion context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionContext {
  /// Expect table names.
  Table,
  /// Expect column names.
  Column,
  /// Expect keywords (fallback when there is no metadata).
  Keyword,
  /// Expect function names.
  Function,
  /// Alias position: suggest nothing.
  None,
}

/// One suggestion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
  pub label: String,
  pub kind: CompletionKind,
  /// Text to insert. Names with spaces get backticks, see [`normalize_ident`].
  pub insert_text: String,
  /// Right-hand annotation: column type, owning schema, etc.
  pub detail: Option<String>,
}

/// A suggestion request: full text, caret byte offset, and the word before the caret.
#[derive(Debug, Clone, Copy)]
pub struct SuggestRequest<'a> {
  /// Full SQL text in the editor.
  pub sql: &'a str,
  /// Caret byte offset.
  pub offset: usize,
  /// Word being typed left of the caret (may be empty; the editor supplies it).
  pub prefix: &'a str,
}

/// Schema index: `database -> table -> columns` (Rust version of the old `DBType.meta`).
pub type SchemaIndex = BTreeMap<String, BTreeMap<String, Columns>>;

/// Fold the flat `all_columns` result into something completion can consume directly.
///
/// The old `api.ts::convertMeta` did the same and recorded the db name as `defaultDatabase`
/// when there was exactly one. That flag decides whether `select |` (no `from` yet) can
/// offer columns, so it is returned too.
pub fn schema_index(columns: &[datasource::types::Metadata]) -> (SchemaIndex, Option<String>) {
  let mut index: SchemaIndex = BTreeMap::new();
  for meta in columns {
    index
      .entry(meta.database.clone())
      .or_default()
      .entry(meta.table.clone())
      .or_default()
      .extend(meta.columns.iter().cloned());
  }

  // As before: a single database is the default one. With several, leave it empty so the user writes `db.table`.
  let databases: Vec<&String> = index.keys().collect();
  let default = if databases.len() == 1 {
    databases.first().map(|name| (*name).clone())
  } else {
    None
  };
  (index, default)
}

/// Columns of one table: `(name, type)`.
pub type Columns = Vec<(String, String)>;

/// Completion metadata. Keys are database / schema names, like the old `CompleteMetaType.tables`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SqlCompletion {
  pub tables: BTreeMap<String, BTreeMap<String, Columns>>,
  pub default_database: Option<String>,
  /// Full paths of the current source's csv / parquet / xlsx files.
  ///
  /// For a non-duckdb source the "table name" typed inside `read_csv_auto('…')` is a path, so a
  /// quote at the caret offers these instead of table identifiers.
  pub files: Vec<String>,
}

impl SqlCompletion {
  pub fn new(tables: BTreeMap<String, BTreeMap<String, Columns>>) -> Self {
    Self {
      tables,
      default_database: None,
      files: Vec::new(),
    }
  }

  pub fn with_default_database(mut self, database: impl Into<String>) -> Self {
    self.default_database = Some(database.into());
    self
  }

  pub fn with_files(mut self, files: Vec<String>) -> Self {
    self.files = files;
    self
  }

  /// Collect (name, type) pairs from one result's column headers.
  ///
  /// `QueryResult.titles` come from DuckDB statement metadata in `datasource`, which is one
  /// round-trip cheaper than querying `information_schema` again.
  pub fn columns_from_titles(result: &QueryResult) -> Columns {
    columns_from_titles(result.titles.as_deref())
  }

  /// Compute the suggestion list.
  pub fn suggest(&self, request: SuggestRequest<'_>) -> Vec<CompletionItem> {
    // The caret is inside a string literal: for non-duckdb sources that literal is the "table
    // name" (`read_csv_auto('…')`), so offer file paths instead of identifiers. Database sources
    // keep their normal behavior - a quote there is just a string value.
    if !self.files.is_empty()
      && let Some(typed) = open_string_tail(request.sql, request.offset)
    {
      return self.path_items(&typed);
    }

    let scan = scan_context(request.sql, request.offset);
    let prefix = request.prefix.to_lowercase();

    let mut items = match scan.kind {
      CompletionContext::None => Vec::new(),
      CompletionContext::Table => self.table_items(scan.qualifier.as_deref()),
      CompletionContext::Column => self.column_items(&scan),
      CompletionContext::Keyword => keyword_items(),
      CompletionContext::Function => function_items(),
    };

    // `last_clause` reports the clause *before* the word being typed, so `select fro|`
    // is still "select" (a column context) and `from users wh|` is still "from".
    // Without this, only the very first keyword can ever be suggested. Add keywords
    // only when the prefix really looks like a clause keyword — an arbitrary
    // identifier prefix must keep returning just columns / tables.
    if !prefix.is_empty()
      && !matches!(
        &scan.kind,
        CompletionContext::Keyword | CompletionContext::Function
      )
      && CLAUSE_KEYWORDS
        .iter()
        .any(|keyword| keyword.starts_with(&prefix))
    {
      items.extend(keyword_items());
    }

    if !prefix.is_empty() {
      items.retain(|item| {
        item.label.to_lowercase().starts_with(&prefix)
          // The old version filtered on the insert text, so backticked names still match a bare prefix.
          || strip_quotes(&item.insert_text)
            .to_lowercase()
            .starts_with(&prefix)
      });
    }

    items
  }

  /// File paths for a quote that started a string literal.
  ///
  /// `typed` is what the user already entered after the quote; matching anywhere in the path
  /// lets them narrow by file name (`orders`) instead of typing a drive letter first.
  fn path_items(&self, typed: &str) -> Vec<CompletionItem> {
    let needle = typed.to_lowercase();
    self
      .files
      .iter()
      .filter(|path| needle.is_empty() || path.to_lowercase().contains(&needle))
      .map(|path| CompletionItem {
        label: path.clone(),
        kind: CompletionKind::File,
        insert_text: path.clone(),
        detail: None,
      })
      .collect()
  }

  fn table_items(&self, qualifier: Option<&str>) -> Vec<CompletionItem> {
    let mut items = Vec::new();
    for (db, tables) in &self.tables {
      // A `db.` prefix is already typed: offer only that database's tables.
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
    // `alias.` before the caret: only columns of that alias's table.
    if let Some(qualifier) = scan.qualifier.as_deref() {
      let columns = self.columns_of_relation(qualifier, &scan.relations);
      return dedupe_columns(columns);
    }

    let mut columns = Vec::new();
    for relation in &scan.relations {
      columns.extend(self.columns_of_relation(&relation.name, &scan.relations));
    }

    // No `from` / `join` (e.g. caret in `select |`): offer every column of the default db.
    // The old version returned nothing here because `tablesInScope` was empty; filling in
    // the default db helps most when editing an empty statement.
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

  /// Find columns by table name or alias.
  fn columns_of_relation(&self, name: &str, relations: &[Relation]) -> Columns {
    // Alias wins: `select u.| from users u`.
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

/// Name and type pairs from `datasource::types::Title`. Empty in, empty out, no panic.
pub fn columns_from_titles(titles: Option<&[datasource::types::Title]>) -> Columns {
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

/// A table reference: `name` is `schema.table` or `table`, `alias` comes from `as x` / `x`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relation {
  pub name: String,
  pub alias: Option<String>,
}

/// Result of one caret-context scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scan {
  pub kind: CompletionContext,
  /// The `x` of a `x.` right before the caret.
  pub qualifier: Option<String>,
  /// Table references of the current statement (used for column completion).
  pub relations: Vec<Relation>,
  /// Clause keyword at the caret, for UI display and test assertions.
  pub clause: Option<String>,
}

/// Scan the context at the caret.
///
/// The decision order follows the old `analyzeContext`: first check whether the caret is in
/// an alias position, then look at the nearest clause. Keywords inside strings or comments
/// do not count.
pub fn scan_context(sql: &str, offset: usize) -> Scan {
  let offset = offset.min(sql.len());
  // Clause and dot only look before the caret; table refs scan the whole statement - in
  // `select | from users` there is no `from` before the caret, yet columns need `users`.
  let before = tokenize(sql, offset);
  let whole = tokenize(sql, sql.len());

  let qualifier = dotted_qualifier(&before);
  let clause = last_clause(&before);

  // After `as` is an alias position: the old version returned `None`, suggesting nothing.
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
      // `main.|` inside `from` means "tables of this db"; the dot only narrows the scope.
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

/// If the caret sits inside a single-quoted literal, the text typed after its opening quote.
///
/// Comments are skipped and doubled quotes (`''`) stay inside the literal, so a quote inside a
/// comment or an escaped quote does not fake an open string. Scanning stops at the caret: a
/// closing quote to its right must not count, or `read_csv_auto('|')` would look closed.
pub fn open_string_tail(sql: &str, offset: usize) -> Option<String> {
  let offset = offset.min(sql.len());
  let bytes = sql.as_bytes();
  let mut i = 0usize;

  while i < offset && i < bytes.len() {
    let c = bytes[i] as char;

    if c == '-' && bytes.get(i + 1) == Some(&b'-') {
      while i < offset && i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
      }
      continue;
    }
    if c == '/' && bytes.get(i + 1) == Some(&b'*') {
      i += 2;
      while i + 1 < offset && i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
        i += 1;
      }
      i = (i + 2).min(offset);
      continue;
    }
    if c == '\'' {
      let start = i;
      i += 1;
      let mut closed = false;
      while i < offset && i < bytes.len() {
        if bytes[i] == b'\'' {
          if bytes.get(i + 1) == Some(&b'\'') {
            i += 2;
            continue;
          }
          i += 1;
          closed = true;
          break;
        }
        i += 1;
      }
      if !closed {
        return Some(sql[start + 1..offset].to_string());
      }
      continue;
    }
    // Backticked / double-quoted identifier: its contents are never a string literal.
    if c == '`' || c == '"' {
      let quote = bytes[i];
      i += 1;
      while i < offset && i < bytes.len() && bytes[i] != quote {
        i += 1;
      }
      i = (i + 1).min(offset);
      continue;
    }
    i += 1;
  }

  None
}

/// One lexical token; only the three fields the decisions need.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Token {
  text: String,
  lower: String,
  /// Byte offset in the source where the token ends.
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

/// Split `sql[..offset]` into tokens, skipping strings, comments and punctuation.
///
/// Only scans up to the caret: text after it cannot change the clause decision and may be
/// half-typed, so counting its keywords would produce wrong suggestions.
fn tokenize(sql: &str, offset: usize) -> Vec<Token> {
  let bytes = sql.as_bytes();
  let mut tokens = Vec::new();
  let mut i = 0usize;
  // The sentinel at the caret: the word being typed (`sel|`) counts as a token, so the
  // "nearest clause" search does not skip the keyword before it.
  while i < offset && i < bytes.len() {
    let c = bytes[i] as char;

    // Line comment
    if c == '-' && bytes.get(i + 1) == Some(&b'-') {
      while i < offset && i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
      }
      continue;
    }
    // Block comment
    if c == '/' && bytes.get(i + 1) == Some(&b'*') {
      i += 2;
      while i + 1 < offset && i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
        i += 1;
      }
      i = (i + 2).min(offset);
      continue;
    }
    // String literal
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
    // Backticked / double-quoted identifier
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

/// Whether the text before the caret ends with `x.` (or `x.y.`).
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

/// Nearest top-level clause. Multi-word clauses (`order by`) collapse into one key.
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
      // Clause boundary: stop at the semicolon of a previous statement so its `from` cannot leak in.
      ";" => return None,
      _ => continue,
    };
    return Some(clause.to_string());
  }
  None
}

/// Extract table references (names and optional aliases after `from` / `join`).
///
/// The old version used tree-sitter's `relation` capture; this uses a lexical cursor and stays
/// permissive: accepts `schema.table`, quoted identifiers and subqueries in parens (ignored).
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

    // Skip whitespace in a comma-separated table list (already dropped by the lexer).
    while let Some(first) = tokens.get(index) {
      // Subquery `from (select ...)`: not parsed, let the join branch handle it.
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

      // Alias: `as x` or a bare identifier (but not a keyword).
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

      // A comma continues the list; anything else ends the clause.
      if tokens.get(index).is_some_and(|t| t.text == ",") {
        index += 1;
        continue;
      }
      break;
    }
  }

  out
}

/// These words end a table list (whatever follows an alias is the next clause or a join condition).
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

/// Backtick identifiers with spaces or keywords (same as the old `normalize`).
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

/// Clause keywords that may follow another clause, e.g. `select ... from`,
/// `from ... where`, `group by ... order by`. Used to keep keyword suggestions
/// available after the first clause while not polluting plain identifier completion.
const CLAUSE_KEYWORDS: &[&str] = &[
  "select", "from", "where", "group", "order", "having", "join", "union", "limit", "offset",
  "qualify", "on", "by", "set", "into", "update", "table", "as",
];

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
    // The old version offered only tables in `from`; columns there would suggest schemas are optional.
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
    // The old version returned null when `fieldName == 'alias'`.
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
    // The caret is past `users` and the clause is from -> table names; no table starts with `em`.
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
    // Keywords inside strings and comments do not take part in clause detection: the real clause before the caret is still select.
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
  fn keywords_are_suggested_after_the_first_clause() {
    // `last_clause` still reports `select` / `from` while the next keyword is
    // being typed, but the user must still get FROM / WHERE / ORDER BY.
    for (sql, prefix, expected) in [
      ("select fro", "fro", "FROM"),
      ("select * from users wh", "wh", "WHERE"),
      ("select id from users ord", "ord", "ORDER"),
      ("select * from users group by na", "na", "name"),
    ] {
      let items = meta().suggest(SuggestRequest {
        sql,
        offset: sql.len(),
        prefix,
      });
      assert!(
        items.iter().any(|item| item.label == expected),
        "{sql:?} with prefix {prefix:?} should suggest {expected}, got {:?}",
        items
          .iter()
          .map(|item| item.label.as_str())
          .collect::<Vec<_>>()
      );
    }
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

  fn metadata(db: &str, table: &str, columns: &[(&str, &str)]) -> datasource::types::Metadata {
    datasource::types::Metadata {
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
    // Old rule: only `uniqBy(colMeta, item => item.database).length == 1` counts as a default database.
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

  // ------------------------------------------------------- non-duckdb file paths

  fn file_meta() -> SqlCompletion {
    SqlCompletion::new(BTreeMap::new()).with_files(vec![
      "C:/data/orders.csv".to_string(),
      "C:/data/sub/b.parquet".to_string(),
    ])
  }

  /// Typing `'` for a non-duckdb source offers the file paths, not identifiers.
  #[test]
  fn quote_offers_file_paths_for_non_duckdb_sources() {
    let sql = "select * from read_csv_auto('";
    let items = file_meta().suggest(SuggestRequest {
      sql,
      offset: sql.len(),
      prefix: "'",
    });

    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|item| item.kind == CompletionKind::File));
    assert!(items.iter().any(|item| item.label == "C:/data/orders.csv"));
  }

  /// Further typing narrows by any part of the path, so a file name is enough.
  #[test]
  fn quoted_path_is_narrowed_by_what_was_typed() {
    let sql = "select * from read_csv_auto('par";
    let items = file_meta().suggest(SuggestRequest {
      sql,
      offset: sql.len(),
      prefix: "'par",
    });

    assert_eq!(items.len(), 1);
    assert_eq!(items[0].label, "C:/data/sub/b.parquet");
  }

  /// A database source has no paths: the quote must fall back to normal behavior (no items).
  #[test]
  fn duckdb_source_offers_no_paths() {
    let sql = "select * from read_csv_auto('";
    assert!(
      meta()
        .suggest(SuggestRequest {
          sql,
          offset: sql.len(),
          prefix: "'",
        })
        .is_empty(),
      "duckdb 数据源不该在引号后弹文件路径"
    );
  }
}
