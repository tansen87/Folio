//! Pure data layer of the database tree (P1-4).
//!
//! Why a separate layer: `datasource::types::TreeNode` is shaped for IPC (`node_type` is a
//! string and `comment` carries column types), while Kit's `TreeItem` needs stable ids and
//! expanded state. Inserting [`DbTree`] means:
//!
//! - search filtering unit-tests without a window;
//! - `TreeItem` construction does not depend on `gpui`, so the UI never concatenates paths.
//!
//! The `id` rule follows the old `TreeNode.path` (`db.schema.table.column`), so expanded
//! state still matches the same node after a tree reload.

use datasource::types::TreeNode;

/// Node kind. The old build kept a `node_type` string (`root` / `database` / `schema` /
/// `table` / `view` / `column` / `csv` / `parquet` / `xlsx` / `path`); the common kinds are
/// an enum here and everything else keeps its raw string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeKind {
  /// Root of the sidebar tree: a data source, not a database object; carries the display name and icon.
  Source,
  Root,
  Database,
  Schema,
  Table,
  View,
  Column,
  Folder,
  /// A file (csv / parquet / xlsx); the extension is kept for icon selection.
  File(String),
}

impl NodeKind {
  pub fn from_type(node_type: &str) -> Self {
    match node_type {
      "root" => NodeKind::Root,
      "database" => NodeKind::Database,
      "schema" => NodeKind::Schema,
      "table" => NodeKind::Table,
      "view" => NodeKind::View,
      "column" => NodeKind::Column,
      "path" => NodeKind::Folder,
      other => NodeKind::File(other.to_string()),
    }
  }

  /// Whether opening this node produces a data view (table / view / file).
  pub fn is_openable(&self) -> bool {
    matches!(
      self,
      NodeKind::Table | NodeKind::View | NodeKind::File(_) | NodeKind::Schema
    )
  }

  /// `gpui-component`'s `IconName` only re-exports the default component subset (106 icons),
  /// which lacks the `database` / `table` icons this tree needs; the complete Lucide set is
  /// `gpui_kit_assets::IconName`, with 1,600+ icons.
  pub fn icon(&self) -> gpui_kit::assets::IconName {
    use gpui_kit::assets::IconName;
    match self {
      NodeKind::Source | NodeKind::Root | NodeKind::Database => IconName::Database,
      NodeKind::Schema => IconName::Braces,
      NodeKind::Table => IconName::Table2,
      NodeKind::View => IconName::Eye,
      // Columns have no icon: in v2 they only show name and type; the asterisk was noise.
      NodeKind::Column => IconName::Asterisk,
      NodeKind::Folder => IconName::Folder,
      NodeKind::File(_) => IconName::FileSpreadsheet,
    }
  }
}

/// Count shown at the right of a source root row (design 0006 §6).
///
/// The finished string used to be built here (`"3 表"`), which put a Chinese label inside the
/// data model and left the sidebar in the old language after a switch. A count is data; the
/// wording belongs to the locale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootMeta {
  Tables(usize),
  Files(usize),
  Columns(usize),
}

impl RootMeta {
  pub fn text(self, locale: app_service::i18n::Locale) -> String {
    match self {
      Self::Tables(count) => locale.count_tables(count),
      Self::Files(count) => locale.count_files(count),
      Self::Columns(count) => locale.count_columns(count),
    }
  }
}

/// Flat static structure of a tree. Expanded state lives in Kit's `TreeState`; this is data only.
#[derive(Debug, Clone)]
pub struct DbNode {
  pub id: String,
  pub name: String,
  pub kind: NodeKind,
  /// Column type (column nodes only), shown at the end of the row.
  pub detail: Option<String>,
  /// Count for a source root row; mutually exclusive with `detail`.
  pub meta: Option<RootMeta>,
  pub children: Vec<DbNode>,
}

#[derive(Debug, Clone, Default)]
pub struct DbTree {
  pub roots: Vec<DbNode>,
}

impl DbTree {
  /// Convert from a datasource `TreeNode`. The root itself is skipped; its children form the tree.
  pub fn from_tree_node(root: &TreeNode) -> Self {
    Self {
      roots: root
        .children
        .as_ref()
        .map(|children| children.iter().map(convert).collect())
        .unwrap_or_default(),
    }
  }

  /// Filter by keyword, returning a subtree that keeps the matching nodes.
  ///
  /// Same rule as the old `TreeView` search: a node is kept if it matches or any descendant
  /// matches; ancestors are expanded by the caller.
  pub fn filter(&self, query: &str) -> Self {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
      return self.clone();
    }

    Self {
      roots: self
        .roots
        .iter()
        .filter_map(|node| filter_node(node, &query))
        .collect(),
    }
  }

  /// Collect every node id, for "expand all".
  pub fn all_ids(&self) -> Vec<String> {
    let mut out = Vec::new();
    for root in &self.roots {
      collect_ids(root, &mut out);
    }
    out
  }

  pub fn is_empty(&self) -> bool {
    self.roots.is_empty()
  }
}

/// One "source tree" in the sidebar: the root is an open file / database, with its schema below.
///
/// v2 merged the source list into the tree, so there is no longer a "current database" - every
/// source stays in the tree and its root is the switch entry point.
#[derive(Debug, Clone)]
pub struct SourceTree {
  pub db_id: String,
  pub display_name: String,
  /// `duckdb` / `folder` / `file`: decides the root icon and meta text.
  pub dialect: String,
  /// Real location on disk (`.duckdb` / folder / single file), as the data layer reported it.
  ///
  /// The row id is `db_id` (a runtime handle such as `db-2`), so "copy path" must use this
  /// instead, otherwise the clipboard gets an id that means nothing outside the process.
  pub source_path: Option<String>,
  pub roots: Vec<DbNode>,
  /// A single-file source has no children: the root is that table, double-click to open it.
  pub openable_root: Option<DbNode>,
}

/// Value "copy path" puts on the clipboard for a row id.
///
/// A source row's id is only the runtime handle (`db-2`), which means nothing outside the
/// process, so it resolves through [`SourceTree::source_path`] to the `.duckdb` / folder / file
/// on disk. Catalog nodes already carry their dotted path (`a.main.users`) as the node id.
pub fn copy_path_for(sources: &[SourceTree], db_id: &str, node_id: &str) -> String {
  if !node_id.is_empty() {
    return node_id.to_string();
  }
  sources
    .iter()
    .find(|source| source.db_id == db_id)
    .and_then(|source| source.source_path.clone())
    .unwrap_or_else(|| db_id.to_string())
}

impl SourceTree {
  pub fn new(
    db_id: impl Into<String>,
    display_name: impl Into<String>,
    dialect: impl Into<String>,
    root: &TreeNode,
  ) -> Self {
    let dialect = dialect.into();
    let mut children = root.children.as_deref().unwrap_or_default();

    // DuckDB returns root -> database -> schema. The source root already stands for the
    // database, so keeping that level would duplicate it ("G10.duckdb > G10").
    if children.len() == 1
      && matches!(
        NodeKind::from_type(&children[0].node_type),
        NodeKind::Database
      )
    {
      children = children[0].children.as_deref().unwrap_or_default();
    }

    let (roots, openable_root) = if dialect == "file" {
      // Single-file source: the root is the file itself (double-click opens it); its fields are
      // that root's children. No same-named child is invented.
      (Vec::new(), Some(convert(root)))
    } else {
      (children.iter().map(convert).collect(), None)
    };

    Self {
      db_id: db_id.into(),
      display_name: display_name.into(),
      dialect,
      source_path: (!root.path.trim().is_empty()).then(|| root.path.clone()),
      roots,
      openable_root,
    }
  }

  pub fn table_count(&self) -> usize {
    let single_file = usize::from(self.openable_root.is_some());
    single_file
      + count_where(&self.roots, |kind| {
        matches!(kind, NodeKind::Table | NodeKind::View | NodeKind::File(_))
      })
  }

  pub fn file_count(&self) -> usize {
    count_where(&self.roots, |kind| matches!(kind, NodeKind::File(_)))
  }

  pub fn column_count(&self) -> usize {
    // A single-file source keeps its fields under `openable_root`, not in `roots`.
    let file_columns = self
      .openable_root
      .as_ref()
      .map(|root| count_where(&root.children, |kind| matches!(kind, NodeKind::Column)))
      .unwrap_or(0);
    file_columns + count_where(&self.roots, |kind| matches!(kind, NodeKind::Column))
  }

  /// Count on the right of the root row: tables for a database, files for a folder, columns for
  /// a single file.
  ///
  /// A file whose fields could not be described has no column nodes; show nothing rather than
  /// a zero.
  pub fn meta(&self) -> Option<RootMeta> {
    match self.dialect.as_str() {
      "file" => {
        let columns = self.column_count();
        (columns > 0).then_some(RootMeta::Columns(columns))
      }
      "folder" => Some(RootMeta::Files(self.file_count())),
      _ => Some(RootMeta::Tables(self.table_count())),
    }
  }

  /// Filter by keyword: a root-name hit keeps the whole tree, otherwise keep only matching branches.
  pub fn filtered(&self, query: &str) -> Option<Self> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
      return Some(self.clone());
    }
    if self.display_name.to_lowercase().contains(&query) {
      return Some(self.clone());
    }

    // Single-file source: its branches are the file's fields.
    if let Some(root) = &self.openable_root {
      return filter_node(root, &query).map(|node| Self {
        openable_root: Some(node),
        roots: Vec::new(),
        ..self.clone()
      });
    }

    let roots = filter_roots(&self.roots, &query);
    if roots.is_empty() {
      None
    } else {
      Some(Self {
        roots,
        ..self.clone()
      })
    }
  }

  /// Number of matches (a root-name hit counts as one).
  pub fn count_matches(&self, query: &str) -> usize {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
      return 0;
    }
    let own = usize::from(self.display_name.to_lowercase().contains(&query));
    // A file root's own name is already counted by `own`; only its fields add more.
    let file_columns = self
      .openable_root
      .as_ref()
      .map(|root| count_matches(&root.children, &query))
      .unwrap_or(0);
    own + file_columns + count_matches(&self.roots, &query)
  }
}

fn count_where(nodes: &[DbNode], pred: impl Fn(&NodeKind) -> bool + Copy) -> usize {
  nodes
    .iter()
    .map(|node| usize::from(pred(&node.kind)) + count_where(&node.children, pred))
    .sum()
}

fn count_matches(nodes: &[DbNode], query: &str) -> usize {
  nodes
    .iter()
    .map(|node| {
      usize::from(node.name.to_lowercase().contains(query)) + count_matches(&node.children, query)
    })
    .sum()
}

/// Filter a set of root nodes, keeping matches and their ancestors.
pub fn filter_roots(roots: &[DbNode], query: &str) -> Vec<DbNode> {
  let query = query.trim().to_lowercase();
  if query.is_empty() {
    return roots.to_vec();
  }
  roots
    .iter()
    .filter_map(|node| filter_node(node, &query))
    .collect()
}

fn convert(node: &TreeNode) -> DbNode {
  DbNode {
    id: node.path.clone(),
    name: node.name.clone(),
    kind: NodeKind::from_type(&node.node_type),
    // The old build put column types in `comment` (see datasource's build_tree).
    detail: node.comment.clone(),
    meta: None,
    children: node
      .children
      .as_ref()
      .map(|children| children.iter().map(convert).collect())
      .unwrap_or_default(),
  }
}

fn filter_node(node: &DbNode, query: &str) -> Option<DbNode> {
  if node.name.to_lowercase().contains(query) {
    return Some(node.clone());
  }

  let children: Vec<DbNode> = node
    .children
    .iter()
    .filter_map(|child| filter_node(child, query))
    .collect();

  if children.is_empty() {
    None
  } else {
    Some(DbNode {
      id: node.id.clone(),
      name: node.name.clone(),
      kind: node.kind.clone(),
      detail: node.detail.clone(),
      meta: None,
      children,
    })
  }
}

fn collect_ids(node: &DbNode, out: &mut Vec<String>) {
  out.push(node.id.clone());
  for child in &node.children {
    collect_ids(child, out);
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn tree() -> DbTree {
    DbTree {
      roots: vec![DbNode {
        id: "db.main".into(),
        name: "main".into(),
        kind: NodeKind::Schema,
        detail: None,
        meta: None,
        children: vec![
          DbNode {
            id: "db.main.users".into(),
            name: "users".into(),
            kind: NodeKind::Table,
            detail: None,
            meta: None,
            children: vec![DbNode {
              id: "db.main.users.email".into(),
              name: "email".into(),
              kind: NodeKind::Column,
              detail: Some("VARCHAR".into()),
              meta: None,
              children: vec![],
            }],
          },
          DbNode {
            id: "db.main.orders".into(),
            name: "orders".into(),
            kind: NodeKind::Table,
            detail: None,
            meta: None,
            children: vec![],
          },
        ],
      }],
    }
  }

  #[test]
  fn maps_node_types() {
    assert_eq!(NodeKind::from_type("table"), NodeKind::Table);
    assert_eq!(NodeKind::from_type("view"), NodeKind::View);
    assert_eq!(NodeKind::from_type("path"), NodeKind::Folder);
    assert_eq!(NodeKind::from_type("csv"), NodeKind::File("csv".into()));
  }

  #[test]
  fn only_data_nodes_are_openable() {
    assert!(NodeKind::Table.is_openable());
    assert!(NodeKind::File("parquet".into()).is_openable());
    assert!(!NodeKind::Column.is_openable());
    assert!(!NodeKind::Database.is_openable());
  }

  #[test]
  fn filter_keeps_ancestors_of_matches() {
    let filtered = tree().filter("users");
    assert_eq!(filtered.roots.len(), 1);
    assert_eq!(filtered.roots[0].name, "main");
    assert_eq!(filtered.roots[0].children.len(), 1);
    assert_eq!(filtered.roots[0].children[0].name, "users");
  }

  #[test]
  fn filter_matches_columns_too() {
    let filtered = tree().filter("email");
    assert_eq!(filtered.roots[0].children.len(), 1);
    assert_eq!(filtered.roots[0].children[0].name, "users");
  }

  #[test]
  fn filter_is_case_insensitive() {
    assert_eq!(tree().filter("USERS").roots.len(), 1);
  }

  #[test]
  fn empty_query_returns_everything() {
    assert_eq!(tree().filter("  ").roots.len(), 1);
  }

  #[test]
  fn filter_without_match_is_empty() {
    assert!(tree().filter("nope").is_empty());
  }

  // ------------------------------------------------------- v2 multi-source

  fn db_root() -> TreeNode {
    TreeNode {
      name: "a.duckdb".into(),
      path: "/tmp/a.duckdb".into(),
      node_type: "root".into(),
      schema: None,
      size: None,
      comment: None,
      children: Some(vec![TreeNode {
        name: "main".into(),
        path: "a.main".into(),
        node_type: "schema".into(),
        schema: Some("main".into()),
        size: None,
        comment: None,
        children: Some(vec![TreeNode {
          name: "users".into(),
          path: "a.main.users".into(),
          node_type: "table".into(),
          schema: Some("main".into()),
          size: None,
          comment: None,
          children: Some(vec![TreeNode {
            name: "email".into(),
            path: "a.main.users.email".into(),
            node_type: "column".into(),
            schema: Some("main".into()),
            size: None,
            comment: Some("VARCHAR".into()),
            children: None,
          }]),
        }]),
      }]),
    }
  }

  fn file_root() -> TreeNode {
    TreeNode {
      name: "a.csv".into(),
      path: "/tmp/a.csv".into(),
      node_type: "csv".into(),
      schema: None,
      size: None,
      comment: None,
      children: None,
    }
  }

  /// Single-file source: datasource returns only the file, so the root is the table (double-click
  /// to open); no same-named child is invented, and `table_count` must count this root.
  #[test]
  fn file_source_uses_the_file_as_its_only_node() {
    let source = SourceTree::new("db-1", "a.csv", "file", &file_root());
    assert!(source.roots.is_empty(), "不再复制一份同名子节点");
    let root = source.openable_root.as_ref().expect("根自身应可打开");
    assert!(matches!(root.kind, NodeKind::File(_)));
    assert!(root.kind.is_openable());
    assert_eq!(source.table_count(), 1);
  }

  /// "Copy path" on a source row must yield the location on disk, not the runtime id.
  #[test]
  fn copy_path_resolves_a_source_row_to_its_location() {
    let source = SourceTree::new("db-2", "a.duckdb", "duckdb", &db_root());
    let sources = vec![source];

    assert_eq!(copy_path_for(&sources, "db-2", ""), "/tmp/a.duckdb");
    // Catalog nodes keep their dotted path; a dangling id falls back to the id.
    assert_eq!(
      copy_path_for(&sources, "db-2", "a.main.users"),
      "a.main.users"
    );
    assert_eq!(copy_path_for(&sources, "db-9", ""), "db-9");
  }

  #[test]
  fn source_meta_depends_on_dialect() {
    let db = SourceTree::new("db-1", "a.duckdb", "duckdb", &db_root());
    assert_eq!(db.meta(), Some(RootMeta::Tables(1)));
    // The wording is the locale's job; the count is the model's.
    assert_eq!(
      db.meta()
        .map(|meta| meta.text(app_service::i18n::Locale::ZhHans)),
      Some("1 表".to_string())
    );
    assert_eq!(
      db.meta()
        .map(|meta| meta.text(app_service::i18n::Locale::En)),
      Some("1 table".to_string())
    );

    let file = SourceTree::new("db-2", "a.csv", "file", &file_root());
    assert_eq!(file.meta(), None, "没有列信息时不写 0 列");
  }

  fn file_root_with_columns() -> TreeNode {
    let mut root = file_root();
    root.children = Some(vec![
      TreeNode {
        name: "id".into(),
        path: "/tmp/a.csv.id".into(),
        node_type: "column".into(),
        schema: None,
        size: None,
        comment: Some("BIGINT".into()),
        children: None,
      },
      TreeNode {
        name: "amount".into(),
        path: "/tmp/a.csv.amount".into(),
        node_type: "column".into(),
        schema: None,
        size: None,
        comment: Some("DOUBLE".into()),
        children: None,
      },
    ]);
    root
  }

  /// csv / parquet / xlsx: the file root carries its fields as children, so expanding the source
  /// shows field names instead of an empty node.
  #[test]
  fn file_source_shows_fields_under_the_root() {
    let source = SourceTree::new("db-1", "a.csv", "file", &file_root_with_columns());
    let root = source.openable_root.as_ref().expect("根自身应可打开");
    let names: Vec<&str> = root
      .children
      .iter()
      .map(|node| node.name.as_str())
      .collect();
    assert_eq!(names, vec!["id", "amount"]);
    assert_eq!(
      root.children[0].detail.as_deref(),
      Some("BIGINT"),
      "字段行要带类型"
    );
    assert_eq!(source.column_count(), 2);
    assert_eq!(source.meta(), Some(RootMeta::Columns(2)));
  }

  #[test]
  fn filter_matches_a_file_field() {
    let source = SourceTree::new("db-1", "a.csv", "file", &file_root_with_columns());
    let filtered = source.filtered("amount").expect("命中字段应保留文件根");
    let root = filtered.openable_root.as_ref().unwrap();
    assert_eq!(root.children.len(), 1);
    assert_eq!(root.children[0].name, "amount");
    assert_eq!(source.count_matches("amount"), 1);
    assert!(source.filtered("nope").is_none());
  }

  /// A child hit keeps its source root; a root-name hit keeps the whole tree.
  #[test]
  fn filtered_keeps_source_root_and_whole_tree_on_name_match() {
    let source = SourceTree::new("db-1", "a.duckdb", "duckdb", &db_root());

    let by_child = source.filtered("users").expect("命中表应保留根");
    assert_eq!(by_child.display_name, "a.duckdb");
    assert_eq!(by_child.roots.len(), 1);
    assert_eq!(by_child.roots[0].children.len(), 1);

    let by_name = source.filtered("a.duck").expect("命中根名");
    assert_eq!(by_name.roots.len(), source.roots.len());

    assert!(source.filtered("nope").is_none());
  }

  #[test]
  fn counts_report_matches_and_tables() {
    let source = SourceTree::new("db-1", "a.duckdb", "duckdb", &db_root());
    assert_eq!(source.table_count(), 1);
    assert_eq!(source.count_matches("users"), 1);
    assert_eq!(source.count_matches("a.duck"), 1, "根名命中算一条");
    assert_eq!(source.count_matches(""), 0);
  }

  #[test]
  fn all_ids_walk_depth_first() {
    let ids = tree().all_ids();
    assert_eq!(
      ids,
      vec![
        "db.main",
        "db.main.users",
        "db.main.users.email",
        "db.main.orders"
      ]
    );
  }

  #[test]
  fn converts_from_datasource_tree_node() {
    let node = TreeNode {
      name: "a.duckdb".into(),
      path: "/tmp/a.duckdb".into(),
      children: Some(vec![TreeNode {
        name: "main".into(),
        path: "db.main".into(),
        children: None,
        node_type: "schema".into(),
        schema: Some("main".into()),
        size: None,
        comment: None,
      }]),
      node_type: "root".into(),
      schema: None,
      size: None,
      comment: None,
    };

    let tree = DbTree::from_tree_node(&node);
    assert_eq!(tree.roots.len(), 1);
    assert_eq!(tree.roots[0].kind, NodeKind::Schema);
  }
}
