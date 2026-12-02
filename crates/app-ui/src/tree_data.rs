//! 数据库树的纯数据层（P1-4）。
//!
//! 拆分理由：`connector::types::TreeNode` 是给 IPC 序列化设计的（`node_type`
//! 是字符串、`comment` 存列类型），而 Kit 的 `TreeItem` 需要稳定的 `id` 和
//! 层级折叠状态。中间加一层 [`DbTree`] 之后：
//!
//! - 搜索过滤可以在这个层做单元测试，不需要窗口；
//! - `TreeItem` 的构造不依赖 `gpui`，避免 UI 层直接拼字符串路径。
//!
//! `id` 的形成规则沿用旧版 `TreeNode.path`（`db.schema.table.column`），
//! 这样「展开状态」在重新加载树之后还能对上同一个节点。

use connector::types::TreeNode;

/// 节点种类。旧版用 `node_type` 字符串（`root` / `database` / `schema` /
/// `table` / `view` / `column` / `csv` / `parquet` / `xlsx` / `path`），
/// 这里把最常见的几类建模成枚举，其余保留原始字符串。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeKind {
  /// 侧栏树的根：一个「数据源」。它不对应库里的对象，只承载显示名与图标。
  Source,
  Root,
  Database,
  Schema,
  Table,
  View,
  Column,
  Folder,
  /// 文件（csv / parquet / xlsx），保留扩展名用于图标选择。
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

  /// 是否是「打开后产出数据视图」的节点（表格/视图/文件）。
  pub fn is_openable(&self) -> bool {
    matches!(
      self,
      NodeKind::Table | NodeKind::View | NodeKind::File(_) | NodeKind::Schema
    )
  }

  /// `gpui-component` 的 `IconName` 只重导出默认组件图标子集（106 个），
  /// 树需要的 `database` / `table` 不在其中；完整 Lucide 集在
  /// `gpui_kit_assets::IconName`，用它才能拿到全部 1,600+ 图标。
  pub fn icon(&self) -> gpui_kit::assets::IconName {
    use gpui_kit::assets::IconName;
    match self {
      NodeKind::Source | NodeKind::Root | NodeKind::Database => IconName::Database,
      NodeKind::Schema => IconName::Braces,
      NodeKind::Table => IconName::Table2,
      NodeKind::View => IconName::Eye,
      // 列不再给图标：v2 里列只保留名字与类型，星号是纯噪音。
      NodeKind::Column => IconName::Asterisk,
      NodeKind::Folder => IconName::Folder,
      NodeKind::File(_) => IconName::FileSpreadsheet,
    }
  }
}

/// 树的扁平静态结构。折叠状态由 Kit 的 `TreeState` 持有，这里只描述数据。
#[derive(Debug, Clone)]
pub struct DbNode {
  pub id: String,
  pub name: String,
  pub kind: NodeKind,
  /// 列类型（仅列节点有值），显示在行尾。
  pub detail: Option<String>,
  pub children: Vec<DbNode>,
}

#[derive(Debug, Clone, Default)]
pub struct DbTree {
  pub roots: Vec<DbNode>,
}

impl DbTree {
  /// 从 connector 的 `TreeNode` 转换。根节点本身不进入树，其 `children` 才是。
  pub fn from_tree_node(root: &TreeNode) -> Self {
    Self {
      roots: root
        .children
        .as_ref()
        .map(|children| children.iter().map(convert).collect())
        .unwrap_or_default(),
    }
  }

  /// 按关键字过滤，返回保留匹配节点的子树。
  ///
  /// 规则与旧版 `TreeView` 的搜索一致：命中节点自身，或其某个后代命中，
  /// 都保留该节点；祖先自动展开（由调用方设置展开态）。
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

  /// 收集所有节点 id，用于「全部展开」。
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

/// 侧栏里的一棵「数据源树」：根是一个已打开的文件 / 库，下面是它的结构。
///
/// v2 把数据源列表并进了树，于是侧栏不再有「当前库」这个概念——
/// 每个数据源都常驻在树里，根节点自己就是切换入口。
#[derive(Debug, Clone)]
pub struct SourceTree {
  pub db_id: String,
  pub display_name: String,
  /// `duckdb` / `folder` / `file`：决定根图标与 meta 文案。
  pub dialect: String,
  pub roots: Vec<DbNode>,
  /// 单文件数据源没有子节点：根自己就是那张表，双击根即可打开。
  pub openable_root: Option<DbNode>,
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

    // DuckDB 的返回是 root → database → schema。数据源根已经承担了 database
    // 的显示职责，再保留那一层会得到「G10.duckdb > G10」的重复。
    if children.len() == 1
      && matches!(
        NodeKind::from_type(&children[0].node_type),
        NodeKind::Database
      )
    {
      children = children[0].children.as_deref().unwrap_or_default();
    }

    let (roots, openable_root) = if children.is_empty() && dialect == "file" {
      // 单文件数据源：connector 只返回文件自身（没有 children）。根就是那张表，
      // 双击根打开它，不再塞一个同名的子节点。
      (Vec::new(), Some(convert(root)))
    } else {
      (children.iter().map(convert).collect(), None)
    };

    Self {
      db_id: db_id.into(),
      display_name: display_name.into(),
      dialect,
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
    count_where(&self.roots, |kind| matches!(kind, NodeKind::Column))
  }

  /// 根行右侧的说明：库给表数，文件夹给文件数，单文件给列数。
  ///
  /// 单文件的列数只有 connector 返回了列节点才有意义（当前的 `FileConnection`
  /// 只返回文件本身），拿不到就不显示，而不是写「0 列」。
  pub fn meta(&self) -> Option<String> {
    match self.dialect.as_str() {
      "file" => {
        let columns = self.column_count();
        (columns > 0).then(|| format!("{columns} 列"))
      }
      "folder" => Some(format!("{} 文件", self.file_count())),
      _ => Some(format!("{} 表", self.table_count())),
    }
  }

  /// 按关键字过滤。根名命中时整棵保留（方便直接展开看），否则只留命中分支。
  pub fn filtered(&self, query: &str) -> Option<Self> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
      return Some(self.clone());
    }
    if self.display_name.to_lowercase().contains(&query) {
      return Some(self.clone());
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

  /// 命中的节点数（根名命中算 1）。
  pub fn count_matches(&self, query: &str) -> usize {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
      return 0;
    }
    let own = usize::from(self.display_name.to_lowercase().contains(&query));
    own + count_matches(&self.roots, &query)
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

/// 过滤一组根节点，保留命中节点及其祖先。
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
    // 旧版把列类型塞在 `comment` 里（见 connector 的 build_tree）。
    detail: node.comment.clone(),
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
        children: vec![
          DbNode {
            id: "db.main.users".into(),
            name: "users".into(),
            kind: NodeKind::Table,
            detail: None,
            children: vec![DbNode {
              id: "db.main.users.email".into(),
              name: "email".into(),
              kind: NodeKind::Column,
              detail: Some("VARCHAR".into()),
              children: vec![],
            }],
          },
          DbNode {
            id: "db.main.orders".into(),
            name: "orders".into(),
            kind: NodeKind::Table,
            detail: None,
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

  // ------------------------------------------------------- v2 多数据源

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

  /// 单文件数据源：connector 只给文件自身，根就是那张表（双击根打开），
  /// 不再塞一个同名的子节点；`table_count` 也要把它算进去。
  #[test]
  fn file_source_uses_the_file_as_its_only_node() {
    let source = SourceTree::new("db-1", "a.csv", "file", &file_root());
    assert!(source.roots.is_empty(), "不再复制一份同名子节点");
    let root = source.openable_root.as_ref().expect("根自身应可打开");
    assert!(matches!(root.kind, NodeKind::File(_)));
    assert!(root.kind.is_openable());
    assert_eq!(source.table_count(), 1);
  }

  #[test]
  fn source_meta_depends_on_dialect() {
    let db = SourceTree::new("db-1", "a.duckdb", "duckdb", &db_root());
    assert_eq!(db.meta().as_deref(), Some("1 表"));

    let file = SourceTree::new("db-2", "a.csv", "file", &file_root());
    assert_eq!(file.meta(), None, "没有列信息时不写 0 列");
  }

  /// 命中子节点时保留它的数据源根；根名命中时整棵保留。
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
  fn converts_from_connector_tree_node() {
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
