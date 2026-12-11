//! Embed the application icon into `folio.exe`.
//!
//! The window / taskbar / Explorer icon is not a runtime asset: gpui-pre's Windows backend
//! registers the window class with the executable's resource id `1`, so the `.ico` has to be
//! linked into the binary (see `folio.rc` and design 0007 §"打包").
//!
//! Non-Windows hosts have no `rc.exe` / `windres`, and the icon is cosmetic, so a missing
//! resource compiler is reported as a warning instead of failing the build.

fn main() {
  println!("cargo:rerun-if-changed=folio.rc");
  println!("cargo:rerun-if-changed=icon/folio.ico");

  if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
    return;
  }

  if let Err(error) = embed_resource::compile("folio.rc", embed_resource::NONE).manifest_optional()
  {
    println!("cargo:warning=未能嵌入 folio.rc, 生成的程序将没有图标: {error}");
  }
}
