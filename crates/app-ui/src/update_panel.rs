//! Software update panel (design `docs/design/0007_auto_update.html`, step 3).
//!
//! One entity, one panel, seven mutually exclusive phases. Every user-visible string comes
//! from the catalogue (`app_service::i18n`); the panel itself only decides **which** key
//! applies to the current phase, never how to word it - a language switch has to reach the
//! open panel too (0006 §10), and `UpdatePhase` therefore stores versions and paths rather
//! than finished sentences.
//!
//! The panel is rendered as an absolutely positioned surface by `AppRoot`, next to the
//! update button in the title bar. Download and install arrive in step 4; until then the
//! buttons that would leave the process are rendered disabled.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use app_service::i18n::Locale;
use app_service::{
  DownloadOutcome, DownloadProgress, InstallHandoff, ServiceError, Text, UpdateInfo, UpdateService,
  UpdateStatus, running_version,
};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::{
  AnyElement, Context, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement,
  ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div, px,
};

use crate::state::AppState;

/// The seven answers the panel can give (design §"面板与七档状态").
///
/// An enum rather than a handful of booleans: "checking" and "up to date" cannot both hold,
/// and the illegal combinations that flags would allow eventually get written by some branch.
#[derive(Debug, Clone)]
pub enum UpdatePhase {
  Idle,
  Checking,
  UpToDate {
    at: Instant,
  },
  Available(UpdateInfo),
  Downloading {
    info: UpdateInfo,
    got: u64,
    total: Option<u64>,
  },
  Ready {
    info: UpdateInfo,
    installer: PathBuf,
  },
  Failed(UpdateFailure),
}

/// Failure causes the panel must distinguish.
///
/// Only the heading is translated; the detail is whatever the network stack / verifier said,
/// kept verbatim so a bug report quotes the same words the user saw (design §"面板").
#[derive(Debug, Clone)]
pub enum UpdateFailure {
  Check(String),
  Download(String),
  Signature(String),
  NoPackage,
}

impl UpdateFailure {
  fn from_error(err: &ServiceError) -> Self {
    let detail = err.detail(Locale::En).into_owned();
    match err {
      ServiceError::Signature(_) => Self::Signature(detail),
      _ => Self::Check(detail),
    }
  }

  /// Failures raised while downloading: a bad signature keeps its own heading, everything
  /// else is a download failure (not a check failure).
  fn from_download(err: &ServiceError) -> Self {
    let detail = err.detail(Locale::En).into_owned();
    match err {
      ServiceError::Signature(_) => Self::Signature(detail),
      _ => Self::Download(detail),
    }
  }

  fn title(&self) -> Text {
    match self {
      Self::Check(_) => Text::UpdateCheckFailed,
      Self::Download(_) => Text::UpdateDownloadFailed,
      Self::Signature(_) => Text::UpdateSignatureFailed,
      Self::NoPackage => Text::NoUpdateForPlatform,
    }
  }

  fn detail(&self) -> Option<&str> {
    match self {
      Self::Check(detail) | Self::Download(detail) | Self::Signature(detail) => {
        (!detail.is_empty()).then_some(detail.as_str())
      }
      Self::NoPackage => None,
    }
  }
}

/// Panel state: the phase and whether the surface is open.
///
/// `open` lives here rather than in `AppRoot` so the click-outside overlay and the title-bar
/// button both have one owner to update.
pub struct UpdatePanel {
  app: Entity<AppState>,
  phase: UpdatePhase,
  open: bool,
  /// Set by the cancel button; the download thread reads it at chunk boundaries.
  cancel: Arc<AtomicBool>,
  /// True between "cancel" and the thread reporting back. The panel keeps showing the
  /// download instead of pretending it is already gone.
  cancelling: bool,
  /// Why handing the installer to the OS failed. Stays in [`UpdatePhase::Ready`] so the
  /// "open folder" escape hatch is next to the failed action (design §"安装").
  handoff_error: Option<String>,
  /// When the last check finished (success or failure). Drives the 30 s reuse window and
  /// the "last checked" line.
  last_check: Option<Instant>,
  /// When the last check failed. Automatic retries wait out the offline backoff.
  last_failure: Option<Instant>,
  /// One periodic task per process; it exits when automatic checking is turned off.
  auto_loop_running: bool,
  /// Repaint the panel (and therefore the title bar) when the language or settings change.
  _app: Subscription,
}

/// Manual checks within this window reuse the previous answer instead of hitting the network.
const REUSE_WINDOW: Duration = Duration::from_secs(30);

/// After a failed check, automatic retries wait this long: a laptop waking from sleep can
/// fire several timers at once, and stacked 8 s timeouts feel like a hang (design §"节流").
const FAILURE_BACKOFF: Duration = Duration::from_secs(10 * 60);

/// The first automatic check waits for the window to become usable (session restore, tree).
const AUTO_CHECK_DELAY: Duration = Duration::from_secs(30);

/// Periodic check interval.
const AUTO_CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// Whether a manual check may reuse the last result.
///
/// Only actual results are reused: a failed check is never echoed back at the user, because
/// pressing "retry" is an explicit request to try again.
fn may_reuse_result(phase: &UpdatePhase, last_check: Option<Instant>, now: Instant) -> bool {
  matches!(
    phase,
    UpdatePhase::UpToDate { .. } | UpdatePhase::Available(_)
  ) && last_check.is_some_and(|at| now.saturating_duration_since(at) < REUSE_WINDOW)
}

/// Whether automatic checks must wait out the offline backoff.
fn in_failure_backoff(last_failure: Option<Instant>, now: Instant) -> bool {
  last_failure.is_some_and(|at| now.saturating_duration_since(at) < FAILURE_BACKOFF)
}

/// Whether a periodic check may run in this phase.
///
/// A discovered version does not change within one process, and a download or install must
/// not be interrupted by a re-check; only idle / settled states are eligible.
fn auto_check_allowed(phase: &UpdatePhase) -> bool {
  !matches!(
    phase,
    UpdatePhase::Checking
      | UpdatePhase::Available(_)
      | UpdatePhase::Downloading { .. }
      | UpdatePhase::Ready { .. }
  )
}

impl UpdatePanel {
  pub fn new(app: Entity<AppState>, cx: &mut Context<Self>) -> Self {
    let handle = cx.observe(&app, |_, _, cx| cx.notify());
    Self {
      app,
      phase: UpdatePhase::Idle,
      open: false,
      cancel: Arc::new(AtomicBool::new(false)),
      cancelling: false,
      handoff_error: None,
      last_check: None,
      last_failure: None,
      auto_loop_running: false,
      _app: handle,
    }
  }

  pub fn phase(&self) -> &UpdatePhase {
    &self.phase
  }

  pub fn open(&self) -> bool {
    self.open
  }

  /// Open or close the surface. Opening a panel that has nothing to show starts a check;
  /// reopening one with a result keeps it (the user asked for "what was the answer").
  pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
    if self.open == open {
      return;
    }
    self.open = open;

    if open && matches!(self.phase, UpdatePhase::Idle | UpdatePhase::Failed(_)) {
      self.check_now(cx);
    } else {
      cx.notify();
    }
  }

  /// Start a check on the background executor (AGENTS §3.2: never block the UI thread).
  ///
  /// A manual click within [`REUSE_WINDOW`] of a settled result reuses that result instead
  /// of hammering the endpoint; the second click usually means "show me again", so the panel
  /// simply repaints (which refreshes the relative "last checked" line).
  pub fn check_now(&mut self, cx: &mut Context<Self>) {
    if matches!(self.phase, UpdatePhase::Checking) {
      return;
    }
    if may_reuse_result(&self.phase, self.last_check, Instant::now()) {
      cx.notify();
      return;
    }

    self.phase = UpdatePhase::Checking;
    cx.notify();

    cx.spawn(async move |this, cx| {
      let result = cx
        .background_executor()
        .spawn(async move { UpdateService::new().check() })
        .await;
      let _ = this.update(cx, |panel, cx| panel.apply(result, cx));
    })
    .detach();
  }

  /// Land a check result. Public so tests can drive every phase without a network.
  pub fn apply(&mut self, result: Result<UpdateStatus, ServiceError>, cx: &mut Context<Self>) {
    let now = Instant::now();
    self.last_check = Some(now);
    self.last_failure = result.as_ref().err().map(|_| now);

    self.phase = match result {
      Ok(UpdateStatus::UpToDate) => UpdatePhase::UpToDate { at: now },
      Ok(UpdateStatus::Available(info)) => UpdatePhase::Available(info),
      Ok(UpdateStatus::NoPackageForPlatform) => UpdatePhase::Failed(UpdateFailure::NoPackage),
      Err(err) => UpdatePhase::Failed(UpdateFailure::from_error(&err)),
    };
    cx.notify();
  }

  /// Start the automatic check loop (30 s after startup, then every 24 h).
  ///
  /// Only one loop runs per process. It re-reads `auto_update` on every tick, so toggling the
  /// checkbox off makes the next tick a no-op; toggling it back on reuses the same loop.
  pub fn start_auto_loop(&mut self, cx: &mut Context<Self>) {
    if self.auto_loop_running || !self.app.read(cx).settings.auto_update {
      return;
    }
    self.auto_loop_running = true;

    cx.spawn(async move |this, cx| {
      // Let session restore and the first query finish before competing for the network.
      cx.background_executor().timer(AUTO_CHECK_DELAY).await;

      loop {
        let keep = this.update(cx, |panel, cx| {
          if !panel.app.read(cx).settings.auto_update {
            return false;
          }
          panel.auto_check(cx);
          true
        });
        if !matches!(keep, Ok(true)) {
          break;
        }
        cx.background_executor().timer(AUTO_CHECK_INTERVAL).await;
      }

      let _ = this.update(cx, |panel, _| panel.auto_loop_running = false);
    })
    .detach();
  }

  /// One automatic attempt, subject to the phase and offline guards.
  fn auto_check(&mut self, cx: &mut Context<Self>) {
    if !self.app.read(cx).settings.auto_update
      || !auto_check_allowed(&self.phase)
      || in_failure_backoff(self.last_failure, Instant::now())
    {
      return;
    }
    self.check_now(cx);
  }

  /// Download the installer in the background, moving progress into the panel on a 100 ms
  /// heartbeat. The channel carries `Progress`; the final state comes back through the
  /// spawned task, so the panel never has to parse a string to know how it ended.
  pub fn start_download(&mut self, info: UpdateInfo, cx: &mut Context<Self>) {
    if matches!(self.phase, UpdatePhase::Downloading { .. }) {
      return;
    }

    self.cancelling = false;
    self.handoff_error = None;
    self.cancel = Arc::new(AtomicBool::new(false));
    let cancel = self.cancel.clone();
    self.phase = UpdatePhase::Downloading {
      info: info.clone(),
      got: 0,
      total: None,
    };
    cx.notify();

    let (sender, receiver) = std::sync::mpsc::channel::<DownloadProgress>();

    cx.spawn(async move |this, cx| {
      let result = cx
        .background_executor()
        .spawn(async move {
          let dir = app_service::update::staging_dir()?;
          UpdateService::new().download_with_progress(&info, &dir, &cancel, &mut |progress| {
            let _ = sender.send(progress);
          })
        })
        .await;
      let _ = this.update(cx, |panel, cx| panel.finish_download(result, cx));
    })
    .detach();

    // Sampling instead of per-chunk `cx.notify`: repainting from the transfer would make the
    // download the frame-rate bottleneck (design §"链路").
    cx.spawn(async move |this, cx| {
      loop {
        cx.background_executor()
          .timer(Duration::from_millis(100))
          .await;

        let mut latest = None;
        while let Ok(progress) = receiver.try_recv() {
          latest = Some(progress);
        }

        let keep = this.update(cx, |panel, cx| {
          let UpdatePhase::Downloading { got, total, .. } = &mut panel.phase else {
            return false;
          };
          if let Some(progress) = latest {
            *got = progress.got;
            *total = progress.total;
            cx.notify();
          }
          true
        });
        if !matches!(keep, Ok(true)) {
          break;
        }
      }
    })
    .detach();
  }

  /// Ask the download to stop. The panel stays on the downloading state until the thread
  /// reports back, showing "cancelling…" rather than pretending the file is already gone.
  pub fn cancel_download(&mut self, cx: &mut Context<Self>) {
    if !matches!(self.phase, UpdatePhase::Downloading { .. }) || self.cancelling {
      return;
    }
    self.cancelling = true;
    self.cancel.store(true, Ordering::Relaxed);
    cx.notify();
  }

  /// Land a download. Cancellation returns to [`UpdatePhase::Available`] so the user can
  /// retry without re-checking.
  fn finish_download(
    &mut self,
    result: Result<DownloadOutcome, ServiceError>,
    cx: &mut Context<Self>,
  ) {
    self.cancelling = false;
    let info = match &self.phase {
      UpdatePhase::Downloading { info, .. } => info.clone(),
      _ => return,
    };

    self.phase = match result {
      Ok(DownloadOutcome::Completed(downloaded)) => UpdatePhase::Ready {
        info,
        installer: downloaded.path,
      },
      Ok(DownloadOutcome::Cancelled) => UpdatePhase::Available(info),
      Err(err) => UpdatePhase::Failed(UpdateFailure::from_download(&err)),
    };
    cx.notify();
  }

  /// Hand the verified installer to the OS. The app only quits once the installer process
  /// actually started, and the session is flushed first: "updated and my tabs are gone" is
  /// the failure users remember (design §"安装").
  pub fn install(&mut self, cx: &mut Context<Self>) {
    let UpdatePhase::Ready { installer, .. } = &self.phase else {
      return;
    };
    let installer = installer.clone();

    match app_service::update::hand_off_installer(&installer) {
      Ok(InstallHandoff::LaunchedInstaller) => {
        self.app.update(cx, |state, cx| {
          state.persist_session();
          state.save_settings(cx);
        });
        cx.quit();
      }
      Ok(InstallHandoff::RevealedFolder) => {}
      Err(err) => {
        // Stay on the ready state: the installer is still on disk, so the folder button is
        // the recovery path. Reveal it once so the user does not have to guess.
        self.handoff_error = Some(err.detail(Locale::En).into_owned());
        let _ = app_service::update::reveal_installer(&installer);
        cx.notify();
      }
    }
  }

  /// Reveal the staged installer in the platform file manager.
  pub fn reveal(&mut self, cx: &mut Context<Self>) {
    let UpdatePhase::Ready { installer, .. } = &self.phase else {
      return;
    };
    let installer = installer.clone();

    if let Err(err) = app_service::update::reveal_installer(&installer) {
      self.handoff_error = Some(err.detail(Locale::En).into_owned());
      cx.notify();
    } else if self.handoff_error.take().is_some() {
      cx.notify();
    }
  }
}

/// Theme colours the panel draws with, copied once per frame.
struct PanelColors {
  ink: Hsla,
  muted: Hsla,
  border: Hsla,
  surface: Hsla,
  accent: Hsla,
  success: Hsla,
  danger: Hsla,
  quiet: Hsla,
  mono: SharedString,
}

impl Render for UpdatePanel {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let locale = self.app.read(cx).locale;
    let auto = self.app.read(cx).settings.auto_update;

    let theme = cx.theme();
    let colors = PanelColors {
      ink: theme.foreground,
      muted: theme.muted_foreground,
      border: theme.border,
      surface: theme.popover,
      accent: theme.sidebar_primary,
      success: theme.success,
      danger: theme.danger,
      quiet: theme.muted,
      mono: theme.mono_font_family.clone(),
    };

    let current = format!("v{}", running_version());
    let (title, version, body, actions) = self.phase_content(&locale, &current, &colors, cx);

    let header = gpui_kit::component::h_flex()
      .items_baseline()
      .justify_between()
      .gap(px(8.))
      .mb(px(8.))
      .child(
        div()
          .text_size(px(12.5))
          .font_weight(FontWeight::SEMIBOLD)
          .text_color(colors.ink)
          .child(title),
      )
      .child(
        div()
          .text_size(px(10.5))
          .font_family(colors.mono.clone())
          .text_color(colors.muted)
          .child(version),
      );

    // One footer row: the set-once switch on the left, this phase's buttons hard right. The
    // buttons used to get a row of their own above the divider, which made the panel grow taller
    // (and the switch hop) as the state changed; the label gives up width first so the buttons
    // never get pushed out of the 320 px panel by a longer translation.
    let footer = div()
      .mt(px(10.))
      .pt(px(9.))
      .border_t_1()
      .border_color(colors.border)
      .child(
        gpui_kit::component::h_flex()
          .items_center()
          .gap(px(6.))
          .child(
            Checkbox::new("update-auto")
              .xsmall()
              .checked(auto)
              .on_click(cx.listener(|this, checked, _, cx| {
                let checked = *checked;
                this.app.update(cx, |state, cx| {
                  state.settings.auto_update = checked;
                  state.save_settings(cx);
                });
                // Turning it on mid-session should take effect now, not after the next launch.
                if checked {
                  this.start_auto_loop(cx);
                }
                cx.notify();
              })),
          )
          .child(
            div()
              .flex_1()
              .min_w_0()
              .truncate()
              .text_size(px(11.))
              .text_color(colors.muted)
              .child(locale.text(Text::AutoCheckOnStartup)),
          )
          .child(
            gpui_kit::component::h_flex()
              .flex_shrink_0()
              .gap(px(6.))
              .children(actions),
          ),
      );

    gpui_kit::component::v_flex()
      .id("update-panel")
      .test_support()
      .occlude()
      .absolute()
      .top(px(38.)) // 44×3 caption cells + 1 px separator with its 10 px gap + three 28 px icons (0003).
      .right(px(203.))
      .w(px(320.))
      .p(px(12.))
      .rounded(px(7.))
      .border_1()
      .border_color(colors.border)
      .bg(colors.surface)
      .shadow_lg()
      .child(header)
      .child(body)
      .child(footer)
  }
}

impl UpdatePanel {
  /// Title, right-hand version line, body and the phase's buttons.
  ///
  /// The buttons come back unwrapped: `render` puts them in the footer row, to the right of the
  /// "check on startup" switch, so the panel keeps one row of height per state.
  ///
  /// Kept as one match so the compiler forces every phase to answer all four slots.
  fn phase_content(
    &self,
    locale: &Locale,
    current: &str,
    colors: &PanelColors,
    cx: &mut Context<Self>,
  ) -> (SharedString, SharedString, AnyElement, Vec<AnyElement>) {
    let PanelColors {
      ink,
      muted,
      accent,
      success,
      danger,
      quiet,
      ..
    } = *colors;
    let mono = colors.mono.clone();
    let row = |icon: IconName, color: Hsla, content: AnyElement| -> AnyElement {
      gpui_kit::component::h_flex()
        .items_start()
        .gap(px(8.))
        .text_size(px(11.5))
        .text_color(muted)
        .child(Icon::new(icon).xsmall().text_color(color).mt(px(2.)))
        .child(div().flex_1().min_w_0().child(content))
        .into_any_element()
    };

    match &self.phase {
      UpdatePhase::Idle => (
        locale.text(Text::SoftwareUpdate).into(),
        current.to_string().into(),
        div()
          .text_size(px(11.5))
          .text_color(muted)
          .child(locale.text(Text::UpdateIdleHint))
          .into_any_element(),
        vec![
          action_button("update-check", locale.text(Text::CheckNow), true)
            .on_click(cx.listener(|this, _, _, cx| this.check_now(cx)))
            .into_any_element(),
        ],
      ),

      UpdatePhase::Checking => (
        locale.text(Text::SoftwareUpdate).into(),
        current.to_string().into(),
        row(
          IconName::Loader,
          muted,
          div().child(locale.text(Text::Checking)).into_any_element(),
        ),
        vec![
          action_button("update-checking", locale.text(Text::Checking), false)
            .disabled(true)
            .into_any_element(),
        ],
      ),

      UpdatePhase::UpToDate { at } => (
        locale.text(Text::SoftwareUpdate).into(),
        current.to_string().into(),
        row(
          IconName::CircleCheck,
          success,
          gpui_kit::component::v_flex()
            .gap(px(2.))
            .child(
              div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink)
                .child(locale.text(Text::UpToDate)),
            )
            .child(
              div()
                .font_family(mono.clone())
                .child(locale.last_checked(at.elapsed().as_secs())),
            )
            .into_any_element(),
        ),
        vec![
          action_button("update-again", locale.text(Text::CheckAgain), false)
            .on_click(cx.listener(|this, _, _, cx| this.check_now(cx)))
            .into_any_element(),
        ],
      ),

      UpdatePhase::Available(info) => {
        let version: SharedString = locale
          .update_available(current, &format!("v{}", info.version))
          .into();
        let mut content = gpui_kit::component::v_flex().gap(px(8.));
        content = content.child(row(
          IconName::RefreshCw,
          accent,
          div()
            .font_family(mono.clone())
            .child(info.pub_date.clone().unwrap_or_default())
            .into_any_element(),
        ));
        if !info.notes.trim().is_empty() {
          content = content.child(
            div()
              .p(px(8.))
              .rounded(px(5.))
              .bg(quiet)
              .text_size(px(11.))
              .text_color(muted)
              .line_clamp(4)
              .child(info.notes.clone()),
          );
        }

        (
          locale.text(Text::UpdateFound).into(),
          version,
          content.into_any_element(),
          vec![
            action_button("update-later", locale.text(Text::Later), false)
              .on_click(cx.listener(|this, _, _, cx| this.set_open(false, cx)))
              .into_any_element(),
            action_button(
              "update-download",
              locale.text(Text::DownloadAndInstall),
              true,
            )
            .on_click(cx.listener(|this, _, _, cx| {
              if let UpdatePhase::Available(info) = this.phase.clone() {
                this.start_download(info, cx);
              }
            }))
            .into_any_element(),
          ],
        )
      }

      UpdatePhase::Downloading { info, got, total } => {
        let percent = match total {
          Some(total) if *total > 0 => ((*got).min(*total) * 100 / *total) as f32,
          _ => 0.,
        };
        (
          locale.text(Text::SoftwareUpdate).into(),
          format!("v{} · {}%", info.version, percent as u32).into(),
          gpui_kit::component::v_flex()
            .gap(px(6.))
            .child(
              Progress::new("update-progress")
                .xsmall()
                .value(percent)
                .color(accent),
            )
            .child(
              gpui_kit::component::h_flex()
                .justify_between()
                .text_size(px(10.))
                .font_family(mono.clone())
                .text_color(muted)
                .child(locale.download_progress(*got, *total)),
            )
            .into_any_element(),
          vec![
            action_button(
              "update-cancel",
              if self.cancelling {
                locale.text(Text::UpdateCancelling)
              } else {
                locale.text(Text::CancelDownload)
              },
              false,
            )
            .disabled(self.cancelling)
            .on_click(cx.listener(|this, _, _, cx| this.cancel_download(cx)))
            .into_any_element(),
          ],
        )
      }

      UpdatePhase::Ready { info, installer: _ } => {
        let mut body = gpui_kit::component::v_flex().gap(px(8.)).child(row(
          IconName::CircleCheck,
          success,
          gpui_kit::component::v_flex()
            .gap(px(2.))
            .child(
              div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink)
                .child(locale.text(Text::UpdateReady)),
            )
            .child(div().child(locale.text(Text::SignatureVerified)))
            .child(div().child(locale.text(Text::InstallWillQuit)))
            .into_any_element(),
        ));
        if let Some(detail) = &self.handoff_error {
          body = body.child(row(
            IconName::CircleAlert,
            danger,
            div()
              .font_family(mono.clone())
              .child(detail.clone())
              .into_any_element(),
          ));
        }

        (
          locale.text(Text::SoftwareUpdate).into(),
          format!("v{}", info.version).into(),
          body.into_any_element(),
          vec![
            action_button("update-folder", locale.text(Text::OpenFolder), false)
              .on_click(cx.listener(|this, _, _, cx| this.reveal(cx)))
              .into_any_element(),
            action_button("update-install", locale.text(Text::InstallNow), true)
              .on_click(cx.listener(|this, _, _, cx| this.install(cx)))
              .into_any_element(),
          ],
        )
      }

      UpdatePhase::Failed(failure) => {
        let body = match failure.detail() {
          Some(detail) => row(
            IconName::CircleAlert,
            danger,
            div()
              .font_family(mono.clone())
              .child(detail.to_string())
              .into_any_element(),
          ),
          None => div().into_any_element(),
        };
        let buttons = match failure {
          UpdateFailure::Signature(_) => vec![
            action_button("update-page", locale.text(Text::OpenDownloadPage), false)
              .disabled(true)
              .into_any_element(),
          ],
          _ => vec![
            action_button("update-retry", locale.text(Text::CheckAgain), false)
              .on_click(cx.listener(|this, _, _, cx| this.check_now(cx)))
              .into_any_element(),
          ],
        };

        (
          locale.text(failure.title()).into(),
          current.to_string().into(),
          body,
          buttons,
        )
      }
    }
  }
}

/// A panel button: 26 px high, tighter than the 28 px title-bar icons so the layers read.
fn action_button(id: &'static str, label: &'static str, primary: bool) -> Button {
  let button = Button::new(id)
    .small()
    .h(px(26.))
    .px(px(10.))
    .label(label.to_string());
  if primary { button.primary() } else { button }
}

#[cfg(test)]
mod tests {
  use super::*;
  use app_service::{Manifest, current_target};

  /// An `Available` phase built through the public manifest path, so the test does not need
  /// a semver dependency of its own.
  fn available() -> UpdatePhase {
    let target = current_target();
    let json = format!(
      r#"{{"version":"0.2.0","platforms":{{"{target}":{{"url":"https://example.com/Folio.exe","signature":"sig"}}}}}}"#
    );
    let manifest = Manifest::parse(json.as_bytes()).expect("fixture parses");
    UpdatePhase::Available(
      manifest
        .for_target(target)
        .expect("fixture targets the running platform"),
    )
  }

  fn seconds_ago(seconds: u64) -> Instant {
    Instant::now()
      .checked_sub(Duration::from_secs(seconds))
      .expect("instant in the past")
  }

  #[test]
  fn a_settled_result_is_reused_within_thirty_seconds() {
    let now = Instant::now();
    let phase = UpdatePhase::UpToDate { at: now };
    assert!(may_reuse_result(&phase, Some(seconds_ago(5)), now));
    assert!(!may_reuse_result(&phase, Some(seconds_ago(31)), now));
    // Nothing to reuse without a result, and a failure is retried on demand.
    assert!(!may_reuse_result(
      &UpdatePhase::Idle,
      Some(seconds_ago(5)),
      now
    ));
    assert!(!may_reuse_result(
      &UpdatePhase::Failed(UpdateFailure::NoPackage),
      Some(seconds_ago(5)),
      now
    ));
  }

  #[test]
  fn automatic_checks_back_off_for_ten_minutes_after_a_failure() {
    let now = Instant::now();
    assert!(in_failure_backoff(Some(seconds_ago(60)), now));
    assert!(!in_failure_backoff(Some(seconds_ago(11 * 60)), now));
    assert!(!in_failure_backoff(None, now));
  }

  #[test]
  fn a_discovered_version_stops_the_periodic_check() {
    assert!(!auto_check_allowed(&available()));
    assert!(!auto_check_allowed(&UpdatePhase::Checking));
    assert!(auto_check_allowed(&UpdatePhase::Idle));
    assert!(auto_check_allowed(&UpdatePhase::Failed(
      UpdateFailure::NoPackage
    )));
  }
}
