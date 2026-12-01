//! SQL 编辑器（P2-1 / P2-2）：`EditorState` + tree-sitter-sql 高亮 + 补全 provider。
//!
//! 替代旧版 `MonacoEditor.tsx` + `useRegister.tsx` + `completion.ts` +
//! `analyze.ts`。能力对照见迁移方案 §5.6：
//!
//! | 旧能力 | 现在 |
//! | --- | --- |
//! | 文本编辑 / 撤销 | [`EditorState`]（`CodeEditor` 模式） |
//! | 语法高亮 | `gpui-kit` 的 `tree-sitter-sql` 特性（`tree-sitter-sequel` 语法） |
//! | 行号 / 代码折叠 | `EditorState::new` 默认开启，折叠依赖 tree-sitter |
//! | 自动补全 | [`SqlCompletionProvider`] → `app_service::sql_completion` |
//! | 悬停提示 | [`SqlHoverProvider`] → `sql_completion::SqlCompletion::hover` |
//! | SQL 格式化 | `SqlFormatter`（工具栏按钮，不占编辑器） |
//! | SQL 结构分析 | 补全用词法扫描（见 `sql_completion` 模块注释） |
//!
//! **为什么高亮不需要额外配置**：`gpui-component` 在 `input::init` 里装了
//! `LanguageProvider`，`EditorState::language("sql")` 会去
//! `LanguageRegistry` 找同名语法。`gpui-kit` 打开 `tree-sitter-sql` 特性后
//! `Language::Sql` 才存在；如果没开特性，`language("sql")` 会退化成纯文本
//! （不报错、也不高亮），所以 Cargo.toml 里的特性必须保留。
//!
//! **补全的触发方式**：与 Monaco 版一致，输入时按 `is_completion_trigger`
//! 决定是否弹菜单；`Ctrl-Space` 走 `ShowCompletions`（Kit 自带绑定，作用域
//! 是 `Input && mode == editor`，即 [`Editor`] 渲染出的元素）。EOF 不做处理。
//!
//! **悬停提示**：`EditorState` 自己处理鼠标移动的防抖与弹层定位，我们只需
//! 提供一个 [`HoverProvider`]。内容来自同一份补全素材，判定逻辑在
//! `app_service::sql_completion::hover`（纯函数，可单测）。

use std::rc::Rc;

use app_service::sql_completion::{
  CompletionItem as SqlItem, CompletionKind, SqlCompletion, SuggestRequest,
};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::language_config::LanguageConfig;
use gpui_kit::component::input::{
  Editor, EditorState, GutterStyle, HoverProvider, InputEvent, Rope, RopeExt as _,
  set_language_config,
};
use gpui_kit::{
  App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
  Styled as _, Subscription, Task, Window, div, px,
};
use lsp_types::{
  CompletionContext as LspContext, CompletionItem, CompletionItemKind, CompletionResponse, Hover,
  HoverContents, MarkupContent, MarkupKind, Position, Range as LspRange,
};

/// 补全素材的来源。编辑器每次请求补全都读一次，因此换库 / 换表后立即生效。
pub type MetaSource = Rc<dyn Fn(&App) -> SqlCompletion>;

/// 编辑器外壳：持有 `EditorState`、补全素材来源与变更回调。
pub struct SqlEditor {
  state: Entity<EditorState>,
  meta: MetaSource,
  /// 上一次提交给 `EditorState` 的内容，用于避免「外部 set_value → 触发
  /// Change → 又写回外部」的回环。
  last_synced: String,
  _subscription: Subscription,
}

impl SqlEditor {
  /// 创建编辑器。`on_change` 在每次内容变化后被调用（旧版 `onChange`）。
  pub fn new(
    window: &mut Window,
    cx: &mut Context<Self>,
    initial: &str,
    meta: MetaSource,
    on_change: impl Fn(&str, &mut App) + 'static,
  ) -> Self {
    let state = cx.new(|cx| {
      EditorState::new(window, cx)
        .default_value(initial)
        .language("sql")
        .line_number(true)
        .folding(true)
        .tab_size(gpui_kit::component::input::TabSize {
          tab_size: 2,
          hard_tabs: false,
        })
    });

    // 补全 provider 必须在 `EditorState` 建好之后装，且装完要 `refresh`：
    // 文档注释明确「运行时替换 provider 要等到下次文本变化才生效」。
    let provider: Rc<dyn gpui_kit::component::input::CompletionProvider> =
      Rc::new(SqlCompletionProvider { meta: meta.clone() });
    let hover: Rc<dyn HoverProvider> = Rc::new(SqlHoverProvider { meta: meta.clone() });
    state.update(cx, |state, cx| {
      state.lsp_mut().completion_provider = Some(provider);
      state.lsp_mut().hover_provider = Some(hover);
      state.refresh(cx);
    });

    let subscription = cx.subscribe_in(&state, window, move |this, _, event, _window, cx| {
      if let InputEvent::Change = event {
        let value = this.state.read(cx).value().to_string();
        if value == this.last_synced {
          return;
        }
        this.last_synced = value.clone();
        on_change(&value, cx);
      }
    });

    Self {
      state,
      meta,
      last_synced: initial.to_string(),
      _subscription: subscription,
    }
  }

  pub fn state(&self) -> &Entity<EditorState> {
    &self.state
  }

  pub fn value(&self, cx: &App) -> String {
    self.state.read(cx).value().to_string()
  }

  /// 用外部内容覆盖编辑器。内容相同则不动，避免打断光标与撤销栈。
  pub fn set_value(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
    if self.state.read(cx).value().as_ref() == value {
      return;
    }
    self.last_synced = value.to_string();
    self
      .state
      .update(cx, |state, cx| state.set_value(value, window, cx));
  }

  /// 当前选区文本；没有选区时返回 [`None`]（旧版 `getSelectionText`）。
  ///
  /// 旧版用它实现「只执行选中的那段 SQL」。`EditorState` 暴露的是字节偏移，
  /// 这里按字符边界切，避免把中文注释切坏。
  pub fn selection(&self, cx: &App) -> Option<String> {
    let state = self.state.read(cx);
    let range = state.selected_range();
    if range.start == range.end {
      return None;
    }
    let text = state.value();
    let start = clamp_to_char_boundary(&text, range.start);
    let end = clamp_to_char_boundary(&text, range.end);
    (start < end).then(|| text[start..end].to_string())
  }

  /// 执行用文本：选区优先，其次全文（旧版 `getStmt`）。
  pub fn executable_sql(&self, cx: &App) -> Option<String> {
    self
      .selection(cx)
      .or_else(|| {
        let all = self.value(cx);
        (!all.trim().is_empty()).then_some(all)
      })
      .map(|sql| sql.trim().to_string())
      .filter(|sql| !sql.is_empty())
  }

  /// 当前补全素材（供测试与「表名补全」类断言使用）。
  pub fn meta(&self, cx: &App) -> SqlCompletion {
    (self.meta)(cx)
  }
}

impl Render for SqlEditor {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let border = cx.theme().border;
    div()
      .size_full()
      .min_h_0()
      .border_1()
      .border_color(border)
      .rounded(cx.theme().radius)
      .overflow_hidden()
      .child(
        Editor::new(&self.state)
          .appearance(true)
          .bordered(false)
          .gutter_style(GutterStyle::default().with_gap(px(14.)))
          .size_full(),
      )
  }
}

/// 按字节偏移切字符串时夹到最近的字符边界。
fn clamp_to_char_boundary(text: &str, offset: usize) -> usize {
  let mut offset = offset.min(text.len());
  while offset > 0 && !text.is_char_boundary(offset) {
    offset -= 1;
  }
  offset
}

/// 把 `app_service` 的补全结果转成 LSP 类型（`gpui-base` 的 provider 接口）。
struct SqlCompletionProvider {
  meta: MetaSource,
}

impl gpui_kit::component::input::CompletionProvider for SqlCompletionProvider {
  fn completions(
    &self,
    text: &gpui_kit::component::input::Rope,
    offset: usize,
    trigger: LspContext,
    _window: &mut Window,
    cx: &mut App,
  ) -> gpui_kit::Task<anyhow::Result<CompletionResponse>> {
    let sql = text.to_string();
    let opts = (self.meta)(cx);

    // 光标前的词：`EditorState` 已经给出 query（触发字符），但手动
    // `Ctrl-Space` 时 `trigger_character` 为 `None`，需要自己取。
    let prefix = trigger
      .trigger_character
      .filter(|q| !q.is_empty())
      .unwrap_or_else(|| word_before(&sql, offset));

    let items = opts.suggest(SuggestRequest {
      sql: &sql,
      offset,
      prefix: &prefix,
    });

    let items: Vec<CompletionItem> = items.into_iter().map(to_lsp_item).collect();

    gpui_kit::Task::ready(Ok(CompletionResponse::Array(items)))
  }

  /// 什么时候弹菜单：旧版 `monacoConfig.ts` 的触发字符是
  /// `['.', ' ', '(', "'", '"', '`', '\n']`，外加「正在输入标识符」。
  ///
  /// 这里保持同一组规则，但去掉 `'` / `"` / '`' —— 在 Kit 里这三个字符会先
  /// 被自动闭合规则处理，此时弹出菜单会挡住用户继续输入字符串。
  fn is_completion_trigger(&self, offset: usize, new_text: &str, cx: &mut App) -> bool {
    let _ = cx;
    let _ = offset;
    if new_text.is_empty() {
      return false;
    }
    let ch = new_text.chars().last().unwrap_or_default();
    ch.is_alphanumeric() || ch == '_' || matches!(ch, '.' | '(' | '\n')
  }

  fn resolve_completions(
    &self,
    _indices: Vec<usize>,
    _completions: Rc<std::cell::RefCell<Box<[lsp_types::request::Completion]>>>,
    _: &mut App,
  ) -> gpui_kit::Task<anyhow::Result<bool>> {
    gpui_kit::Task::ready(Ok(false))
  }
}

/// 光标左侧的标识符（用于手动触发补全时收窄候选）。
fn word_before(sql: &str, offset: usize) -> String {
  let offset = clamp_to_char_boundary(sql, offset);
  let head = &sql[..offset];
  head
    .chars()
    .rev()
    .take_while(|c| c.is_alphanumeric() || *c == '_')
    .collect::<String>()
    .chars()
    .rev()
    .collect()
}

/// 悬停提示 provider（P2-6）。
///
/// 判定与文案都在 `app_service::sql_completion::hover` 里，这里只做
/// 「字节偏移 → LSP 位置」的换算和包装。编辑器负责 150ms 防抖、鼠标移动
/// 取消、弹层定位，我们不需要在这些地方重复实现。
struct SqlHoverProvider {
  meta: MetaSource,
}

impl HoverProvider for SqlHoverProvider {
  fn hover(
    &self,
    text: &Rope,
    offset: usize,
    _window: &mut Window,
    cx: &mut App,
  ) -> Task<anyhow::Result<Option<Hover>>> {
    let sql = text.to_string();
    let meta = (self.meta)(cx);
    let Some(info) = meta.hover(&sql, offset) else {
      return Task::ready(Ok(None));
    };

    // 区间用 LSP 的「行:列」表达，编辑器据此给符号加下划线。
    let hover = Hover {
      contents: HoverContents::Markup(MarkupContent {
        kind: MarkupKind::Markdown,
        value: info.markdown,
      }),
      range: Some(LspRange {
        start: position_of(text, info.range.start),
        end: position_of(text, info.range.end),
      }),
    };
    Task::ready(Ok(Some(hover)))
  }
}

/// 字节偏移 → LSP 位置。`RopeExt::offset_to_position` 是内部 trait 方法，
/// 这里用同样的语义（0 基行号、UTF-16 列号）。
fn position_of(text: &Rope, offset: usize) -> Position {
  text.offset_to_position(offset)
}

fn to_lsp_item(item: SqlItem) -> CompletionItem {
  CompletionItem {
    label: item.label,
    kind: Some(lsp_kind(item.kind)),
    detail: item.detail,
    insert_text: Some(item.insert_text),
    ..Default::default()
  }
}

fn lsp_kind(kind: CompletionKind) -> CompletionItemKind {
  match kind {
    CompletionKind::Table => CompletionItemKind::CLASS,
    CompletionKind::Column => CompletionItemKind::FIELD,
    CompletionKind::Keyword => CompletionItemKind::KEYWORD,
    CompletionKind::Function => CompletionItemKind::FUNCTION,
    CompletionKind::Database => CompletionItemKind::MODULE,
  }
}

/// SQL 的语言配置：注释、括号、自动闭合对。
///
/// Kit 只内置了 `text` / `json` / `python` 三套编辑规则，其余语言走
/// [`LanguageConfig::default`]（`(`/`[`/`{` 与引号自动闭合）。SQL 需要把
/// `--` 认成行注释，否则在注释里输入括号会被自动闭合、折叠也会算错。
pub fn install_language_config(cx: &mut App) {
  use gpui_kit::component::input::{AutoClosingPair, BracketPair, SyntaxContext};

  let config = LanguageConfig::default()
    .brackets([BracketPair::new("(", ")"), BracketPair::new("[", "]")])
    .auto_closing_pairs(
      [
        AutoClosingPair::new("(", ")"),
        AutoClosingPair::new("[", "]"),
        AutoClosingPair::new("'", "'"),
        AutoClosingPair::new("\"", "\""),
      ]
      .into_iter()
      .map(|pair| pair.not_in([SyntaxContext::String, SyntaxContext::Comment])),
    );
  set_language_config("sql", config, cx);
}

/// 供 UI 复用的 `SharedString` 转换，避免各视图各写一遍 `into()`。
pub fn shared(text: impl Into<SharedString>) -> SharedString {
  text.into()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn word_before_extracts_identifier() {
    let sql = "select * from use";
    assert_eq!(word_before(sql, sql.len()), "use");
    let sql = "select * from users where id = 1";
    assert_eq!(word_before(sql, sql.len()), "1");
    assert_eq!(word_before("select * from ", 14), "");
  }

  #[test]
  fn word_before_handles_multibyte() {
    // 中文注释里的偏移必须落在字符边界上。
    let sql = "-- 查询\nselect";
    assert_eq!(word_before(sql, sql.len()), "select");
    // 落在「查」的中间字节时夹到边界，不 panic。
    let mid = 3;
    assert_eq!(word_before(sql, mid), "");
  }

  #[test]
  fn clamp_never_splits_chars() {
    let text = "中文";
    for offset in 0..=text.len() {
      let clamped = clamp_to_char_boundary(text, offset);
      assert!(text.is_char_boundary(clamped));
    }
  }

  #[test]
  fn lsp_kind_mapping_matches_legacy() {
    // 旧版 convertKind：TABLE→Class / COLUMN→Field / KEYWORD→Keyword / FUNCTION→Function
    assert_eq!(lsp_kind(CompletionKind::Table), CompletionItemKind::CLASS);
    assert_eq!(lsp_kind(CompletionKind::Column), CompletionItemKind::FIELD);
    assert_eq!(
      lsp_kind(CompletionKind::Keyword),
      CompletionItemKind::KEYWORD
    );
    assert_eq!(
      lsp_kind(CompletionKind::Function),
      CompletionItemKind::FUNCTION
    );
    assert_eq!(
      lsp_kind(CompletionKind::Database),
      CompletionItemKind::MODULE
    );
  }

  #[test]
  fn insert_text_is_preserved_for_replacement() {
    // 替换范围由 Kit 的 `trigger_start_offset` 决定（provider 返回的 query），
    // 这里只保证 insert_text 不被改写。
    let item = to_lsp_item(SqlItem {
      label: "email".into(),
      kind: CompletionKind::Column,
      insert_text: "email".into(),
      detail: Some("VARCHAR".into()),
    });
    assert_eq!(item.label, "email");
    assert_eq!(item.insert_text.as_deref(), Some("email"));
    assert_eq!(item.detail.as_deref(), Some("VARCHAR"));
    assert_eq!(item.kind, Some(CompletionItemKind::FIELD));
  }
}
