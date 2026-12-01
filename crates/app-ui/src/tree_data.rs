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
  /// 树需要的 `database` / `table` / `asterisk` 不在其中；完整 Lucide 集在
  /// `gpui_kit_assets::IconName`，用它才能拿到全部 1,600+ 图标。
  pub fn icon(&self) -> gpui_kit::assets::IconName {
    use gpui_kit::assets::IconName;
    match self {
      NodeKind::Root => IconName::Database,
      NodeKind::Database => IconName::Database,
      NodeKind::Schema => IconName::FolderTree,
      NodeKind::Table => IconName::Table,
      NodeKind::View => IconName::Eye,
      NodeKind::Column => IconName::Asterisk,
      NodeKind::Folder => IconName::Folder,
      NodeKind::File(_) => IconName::File,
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
